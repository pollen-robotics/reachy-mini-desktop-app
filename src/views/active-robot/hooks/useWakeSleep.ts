import { useCallback, useEffect, useRef, useState } from 'react';
import { buildApiUrl, DAEMON_CONFIG, fetchWithTimeout } from '../../../config/daemon';
import { ROBOT_STATUS } from '../../../constants/robotStatus';
import { useDaemonEventBus } from '../../../hooks/daemon/useDaemonEventBus';
import { selectCanSleep, selectCanWake } from '../../../store/slices/robotSlice';
import useAppStore from '../../../store/useAppStore';
import type { PowerAction } from '../../../types/robot';
import { telemetry } from '../../../utils/telemetry';
import { waitForPowerMove, waitForReportedMode } from './waitForPowerMove';

interface PowerFailure {
  action: PowerAction;
  message: string;
  retryWithMotorsOn: boolean;
}

export interface UseWakeSleepResult {
  isSleeping: boolean;
  isAwake: boolean;
  isTransitioning: boolean;
  canToggle: boolean;
  canWake: boolean;
  action: PowerAction | null;
  transition: PowerAction | null;
  error: string | null;
  wakeUp: () => Promise<boolean>;
  goToSleep: () => Promise<boolean>;
  toggle: () => Promise<boolean>;
}

async function readMotorMode(signal: AbortSignal): Promise<string> {
  const response = await fetchWithTimeout(
    buildApiUrl('/api/motors/status'),
    { signal },
    DAEMON_CONFIG.TIMEOUTS.COMMAND
  );
  if (!response.ok) throw new Error('Could not read the motor mode.');
  return (await response.json()).mode;
}

async function checkAppLock(signal: AbortSignal): Promise<void> {
  const response = await fetchWithTimeout(
    buildApiUrl('/api/daemon/robot-app-lock-status'),
    { signal },
    DAEMON_CONFIG.TIMEOUTS.COMMAND
  );
  if (response.status === 404) return; // Older daemons don't expose this endpoint.
  if (!response.ok) throw new Error('Could not check who is controlling Reachy.');
  if ((await response.json()).state !== 'free')
    throw new Error('Another app is controlling Reachy.');
}

async function post(path: string, label: string, signal: AbortSignal): Promise<Response> {
  const response = await fetchWithTimeout(
    buildApiUrl(path),
    { method: 'POST', signal },
    DAEMON_CONFIG.TIMEOUTS.COMMAND,
    { label }
  );
  if (!response.ok) throw new Error(`${label} failed (HTTP ${response.status}).`);
  return response;
}

/** Motor telemetry chooses the action. Only a command in flight has a local transition. */
export function useWakeSleep(): UseWakeSleepResult {
  const events = useDaemonEventBus();
  const mode = useAppStore(state => state.robotStateFull.data?.control_mode);
  const [transition, setTransition] = useState<PowerAction | null>(null);
  const [failure, setFailure] = useState<PowerFailure | null>(null);
  const request = useRef<AbortController | null>(null);
  const previousMode = useRef(mode);
  const retryWithMotorsOn = failure?.retryWithMotorsOn ?? false;
  const canWake = useAppStore(state => selectCanWake(state, retryWithMotorsOn));
  const canSleep = useAppStore(selectCanSleep);
  const action = canWake ? 'wake' : canSleep ? 'sleep' : null;

  useEffect(() => {
    const previous = previousMode.current;
    previousMode.current = mode;
    if (previous === mode || request.current) return;
    // A delayed enabled frame can belong to the wake that just failed after enabling torque.
    setFailure(last =>
      last?.retryWithMotorsOn && previous === 'disabled' && mode === 'enabled' ? last : null
    );
  }, [mode]);

  useEffect(
    () => () => {
      if (request.current) {
        request.current.abort();
        useAppStore.getState().setWakeSleepTransitioning(false);
      }
    },
    []
  );

  const run = useCallback(
    async (command: PowerAction): Promise<boolean> => {
      const store = useAppStore.getState();
      const waking = command === 'wake';
      if (
        request.current ||
        !(waking ? selectCanWake(store, retryWithMotorsOn) : selectCanSleep(store))
      )
        return false;

      const controller = new AbortController();
      const { signal } = controller;
      request.current = controller;
      store.setWakeSleepTransitioning(true);
      setTransition(command);
      setFailure(null);
      let enabledForWake = waking && retryWithMotorsOn;

      try {
        await checkAppLock(signal);
        const current = await readMotorMode(signal);
        if (waking && current === 'disabled') {
          await post('/api/motors/set_mode/enabled', 'Enable motors', signal);
          enabledForWake = true;
          await new Promise<void>(resolve => setTimeout(resolve, 300));
        } else if (current !== 'enabled' || (waking && !retryWithMotorsOn)) {
          throw new Error('The motor mode changed. Check Reachy’s status and try again.');
        }

        const movement = waking ? 'wake_up' : 'goto_sleep';
        await waitForPowerMove(
          events,
          async () => {
            const response = await post(
              `/api/move/play/${movement}`,
              waking ? 'Wake up' : 'Go to sleep',
              signal
            );
            return response.json() as Promise<{ uuid?: string }>;
          },
          signal
        );

        const expected = waking ? 'enabled' : 'disabled';
        if (useAppStore.getState().robotStateFull.data?.control_mode !== expected) {
          let confirmed = await readMotorMode(signal);
          // Current daemons release torque in goto_sleep. Older ones need the explicit step after the move ends.
          if (!waking && confirmed === 'enabled') {
            await checkAppLock(signal);
            if (useAppStore.getState().activeMoves.length)
              throw new Error('Another movement is in progress.');
            await post('/api/motors/set_mode/disabled', 'Disable motors', signal);
            confirmed = await readMotorMode(signal);
          }
          if (confirmed !== expected)
            throw new Error(`The daemon did not confirm motors ${expected}.`);
        }
        if (useAppStore.getState().robotStateFull.data?.control_mode !== expected) {
          await waitForReportedMode(events, expected, signal);
        }

        if (waking) {
          if (useAppStore.getState().robotStatus === ROBOT_STATUS.SLEEPING)
            store.transitionTo.ready();
          telemetry.robotWakeUp();
        } else {
          telemetry.robotGoToSleep();
        }
        return true;
      } catch (err) {
        if (!signal.aborted) {
          const message = err instanceof Error ? err.message : String(err);
          setFailure({ action: command, message, retryWithMotorsOn: enabledForWake });
          store.showToast(message, 'error');
        }
        return false;
      } finally {
        request.current = null;
        if (!signal.aborted) {
          store.setWakeSleepTransitioning(false);
          setTransition(null);
        }
      }
    },
    [events, retryWithMotorsOn]
  );

  return {
    action,
    transition,
    error: failure && action === failure.action ? failure.message : null,
    isSleeping: mode === 'disabled',
    isAwake: mode === 'enabled',
    isTransitioning: transition !== null,
    canToggle: action !== null,
    canWake,
    wakeUp: () => run('wake'),
    goToSleep: () => run('sleep'),
    toggle: () => (action ? run(action) : Promise.resolve(false)),
  };
}
