// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonSchedulingFailure } from "./types";

// Streams and whole-input calls share caller-thread time, so separate budgets would multiply
// the work admitted after one host yield. Count active parser work, never consumer suspension.
// Leave a nominal millisecond within a 240 Hz frame for checkpoint overshoot and host work.
// This is a work target, not a frame guarantee: native snapshot costs can overrun it.
// Network publication has its own cadence; reducing traffic must not delay unrelated callbacks.
const TARGET_MILLISECONDS = 3;
let activeBudgets: Map<number, number> | undefined;
let currentTarget = TARGET_MILLISECONDS;

// A backend's larger quantum must not override a concurrent UI caller's smaller one.
// Cache the minimum at acquisition/release; scanner checkpoints do no map traversal.
export const holdWorkBudget = (milliseconds = TARGET_MILLISECONDS): (() => void) => {
  const budgets = (activeBudgets ??= new Map<number, number>());
  budgets.set(milliseconds, (budgets.get(milliseconds) ?? 0) + 1);
  currentTarget = budgets.size === 1 ? milliseconds : Math.min(currentTarget, milliseconds);
  return () => {
    const remaining = (budgets.get(milliseconds) ?? 1) - 1;
    if (remaining > 0) budgets.set(milliseconds, remaining);
    else budgets.delete(milliseconds);
    if (budgets.size === 0) {
      activeBudgets = undefined;
      currentTarget = TARGET_MILLISECONDS;
    } else if (milliseconds === currentTarget && remaining === 0) {
      currentTarget = Infinity;
      budgets.forEach((_count, target) => {
        currentTarget = Math.min(currentTarget, target);
      });
    }
  };
};
// Coarse clocks and cheap outcomes must not let delivery-only loops starve host callbacks.
export const DELIVERY_QUANTUM = 512;
let spent = 0;
let pendingAdmission: Promise<void> | undefined;
let hostTurn: Promise<AzaJsonSchedulingFailure | undefined> | undefined;
let turnFailure: AzaJsonSchedulingFailure | undefined;

export const chargeWork = (milliseconds: number): void => {
  spent += milliseconds;
};

export const hostTurnDue = (): boolean => spent >= currentTarget;

export function waitForHostTurn(
  nextTurn: () => Promise<AzaJsonSchedulingFailure | undefined>,
): Promise<AzaJsonSchedulingFailure | undefined> {
  const requestedTurn = hostTurn;
  // Serial admission lets each resumed caller charge work before the next caller takes its slice.
  const admitted = (pendingAdmission ?? Promise.resolve()).then(async () => {
    if (hostTurn === requestedTurn || hostTurnDue()) {
      try {
        hostTurn = nextTurn();
        turnFailure = await hostTurn;
      } catch (cause) {
        turnFailure = { kind: "scheduling-failed", cause };
      }
      spent = 0;
    }
    return turnFailure;
  });
  // Queue this caller's continuation before the next admission; clear failed waits for retries.
  const released: Promise<void> = admitted.then(() => {
    if (pendingAdmission === released) {
      pendingAdmission = undefined;
      hostTurn = undefined;
      turnFailure = undefined;
    }
    return undefined;
  });
  pendingAdmission = released;
  return admitted;
}
