// SPDX-License-Identifier: Apache-2.0
/* eslint-disable max-classes-per-file -- Keep the private Snapshotter subclass inside the removable live-view factory. */

import type { Scanner, SnapshotState } from "./scan-contract";
import type { AzaJsonViewFeature } from "./types";
import type { RuntimeView } from "./snapshot";
import { Snapshotter, viewText } from "./snapshot";
import { isExactNumber } from "./exact-number";

type PendingText = { parent: object; key: string; text: string };

// Sharing the open tree avoids width-sized copies, but it must not grant writes to parser state.
// Proxies are lazy and cached per accessed container; no tree walk or freeze precedes a reading.
class LiveReader {
  private source: Scanner | undefined;
  private stopped: PendingText | undefined;
  private readonly proxies = new WeakMap<object, object>();

  constructor(source: Scanner) {
    this.source = source;
  }

  detach(): void {
    const source = this.source;
    const parent = source?.build.stack.at(-1);
    const key = parent === undefined ? undefined : this.pendingKey(parent);
    const text = this.pendingText(key);
    if (parent !== undefined && key !== undefined && text !== undefined)
      this.stopped = { parent, key, text };
    this.source = undefined;
  }

  private pendingKey(target: object): string | undefined {
    const source = this.source;
    if (source === undefined) return this.stopped?.parent === target ? this.stopped.key : undefined;
    const build = source.build;
    const depth = build.stack.length - 1;
    // Check identity before decoding pending text: reading a finished branch must not rebuild it.
    if (
      build.stack[depth] !== target ||
      !build.innermostBuilt ||
      build.picks?.retainsScalar() === false
    )
      return undefined;
    return Array.isArray(target) ? String(target.length) : build.keys[depth];
  }

  private pendingText(key: string | undefined): string | undefined {
    if (key === undefined) return undefined;
    const source = this.source;
    if (source === undefined) return this.stopped?.text;
    const text = source.scalars.pending;
    return text === undefined
      ? undefined
      : viewText(source.build, source.cutSuffix.length === 0 ? text : text + source.cutSuffix);
  }

  // recursion bounded: creating a proxy reads no children; each later caller read wraps one child.
  wrap(value: unknown): unknown {
    if (typeof value !== "object" || value === null || isExactNumber(value)) return value;
    const cached = this.proxies.get(value);
    if (cached !== undefined) return cached;
    // A separate empty target preserves proxy invariants even if a caller freezes a completed
    // result through another handle. Virtual descriptors never leak an unwrapped child reference.
    const array = Array.isArray(value);
    const target: object = array ? [] : { __proto__: null };
    const proxy = new Proxy(target, {
      get: (_target, key, receiver): unknown => {
        const pendingKey = this.pendingKey(value);
        const pending =
          key === pendingKey || (array && key === "length")
            ? this.pendingText(pendingKey)
            : undefined;
        if (pending !== undefined && key === pendingKey) return pending;
        if (array && key === "length" && pending !== undefined) return value.length + 1;
        return this.wrap(Reflect.get(value, key, receiver));
      },
      has: (_target, key) => {
        if (Reflect.has(value, key)) return true;
        const pendingKey = this.pendingKey(value);
        return key === pendingKey && this.pendingText(pendingKey) !== undefined;
      },
      ownKeys: () => {
        const keys = Reflect.ownKeys(value);
        const pending = this.pendingKey(value);
        if (
          pending !== undefined &&
          !Object.hasOwn(value, pending) &&
          this.pendingText(pending) !== undefined
        ) {
          // Reflective consumers expect array indexes before length, including a provisional item.
          if (array) keys.splice(keys.indexOf("length"), 0, pending);
          else keys.push(pending);
        }
        return keys;
      },
      getOwnPropertyDescriptor: (_target, key) => {
        const pendingKey = this.pendingKey(value);
        const pending = key === pendingKey ? this.pendingText(pendingKey) : undefined;
        if (pending !== undefined)
          return { configurable: true, enumerable: true, writable: false, value: pending };
        if (array && key === "length") {
          // The shadow array's length is non-configurable and writable; retain those attributes.
          return {
            configurable: false,
            enumerable: false,
            writable: true,
            value: value.length + (this.pendingText(pendingKey) === undefined ? 0 : 1),
          };
        }
        const descriptor = Reflect.getOwnPropertyDescriptor(value, key);
        if (descriptor === undefined) return undefined;
        return {
          configurable: true,
          enumerable: descriptor.enumerable === true,
          writable: false,
          value: this.wrap(Reflect.get(value, key)),
        };
      },
      getPrototypeOf: () => Reflect.getPrototypeOf(value),
      set: () => false,
      deleteProperty: () => false,
      defineProperty: () => false,
      setPrototypeOf: () => false,
      preventExtensions: () => false,
    });
    this.proxies.set(value, proxy);
    return proxy;
  }
}

const createLiveView = (): RuntimeView<"live"> => {
  // Keep optional subclass setup inside the pure factory so unused imports retain no live reader.
  class LiveSnapshotter extends Snapshotter {
    private readonly live: LiveReader;
    constructor(scanner: Scanner) {
      const live = new LiveReader(scanner);
      super(
        scanner,
        false,
        (state: SnapshotState) => live.wrap(state.spine[0]),
        (value) => live.wrap(value),
      );
      this.live = live;
    }
    override detach(): void {
      this.live.detach();
      super.detach();
    }
  }
  return Object.freeze({
    feature: "view",
    mode: "live",
    publicationKind: "live",
    open: (scanner: Scanner) => new LiveSnapshotter(scanner),
    expose: (read) => ({ current: () => ({ kind: "live", outcome: read() }) }),
  } satisfies RuntimeView<"live">);
};

export const liveView: AzaJsonViewFeature<"live"> = /* @__PURE__ */ createLiveView();
