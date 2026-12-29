// SPDX-License-Identifier: Apache-2.0

// Native containers remain cloneable; proxy wrappers are rejected by structured clone.
// The applier calls this only after every edit and identity link in the frame has landed.
export const protectTransferContainer = (target: object): void => {
  Object.freeze(target);
};
