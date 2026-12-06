import { useState, useEffect, useRef } from 'react';
import { useActiveRobotContext } from '../context';
import type { Antennas } from '../../../types/robot';

export interface RobotPowerState {
  isOn: boolean | null;
  isMoving: boolean;
}

interface LastPositions {
  body_yaw: number | null;
  antennas: Antennas | null;
}

/**
 * Hook to extract robot power state from centralized robotStateFull
 * Uses API fields: control_mode, body_yaw, antennas_position
 *
 * Consumes robotStateFull from context (streamed via WebSocket at 20Hz)
 * Does NOT handle crash detection (that's useDaemonHealthCheck's job)
 */
export function useRobotPowerState(isActive: boolean): RobotPowerState {
  const { robotState: contextRobotState, api } = useActiveRobotContext();
  const { robotStateFull } = contextRobotState;
  const DAEMON_CONFIG = api.config as {
    MOVEMENT: { MOVEMENT_DETECTION_TIMEOUT: number };
  };
  const mode = isActive ? robotStateFull?.data?.control_mode : null;
  const isOn = mode === 'enabled' ? true : mode === 'disabled' ? false : null;
  const [isMoving, setIsMoving] = useState(false);

  const lastPositionsRef = useRef<LastPositions | null>(null);
  const movementTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    if (!isActive || !robotStateFull || !robotStateFull.data) {
      setIsMoving(false);
      return;
    }

    const data = robotStateFull.data;

    let moved = false;

    if (data.body_yaw !== undefined && data.antennas_position) {
      const currentPositions: LastPositions = {
        body_yaw: data.body_yaw,
        antennas: data.antennas_position,
      };

      if (lastPositionsRef.current) {
        const yawDiff = Math.abs(
          (currentPositions.body_yaw as number) - (lastPositionsRef.current.body_yaw as number)
        );
        const antennaDiff =
          currentPositions.antennas && lastPositionsRef.current.antennas
            ? Math.abs(currentPositions.antennas[0] - lastPositionsRef.current.antennas[0]) +
              Math.abs(currentPositions.antennas[1] - lastPositionsRef.current.antennas[1])
            : 0;

        if (yawDiff > 0.01 || antennaDiff > 0.01) {
          moved = true;

          if (movementTimeoutRef.current) {
            clearTimeout(movementTimeoutRef.current);
          }
          movementTimeoutRef.current = setTimeout(() => {
            setIsMoving(false);
          }, DAEMON_CONFIG.MOVEMENT.MOVEMENT_DETECTION_TIMEOUT);
        }
      }

      lastPositionsRef.current = currentPositions;
    }

    setIsMoving(moved);

    return () => {
      if (movementTimeoutRef.current) {
        clearTimeout(movementTimeoutRef.current);
      }
    };
  }, [isActive, robotStateFull, DAEMON_CONFIG.MOVEMENT.MOVEMENT_DETECTION_TIMEOUT]);

  return { isOn, isMoving };
}
