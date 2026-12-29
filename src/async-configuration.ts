// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonAsyncOverrides, Planned } from "./async-operation";
import type { AzaJsonParserSettings } from "./options";
import type { AzaJsonInput, AzaJsonResult } from "./types";
import type { WholeRequest } from "./whole-operation";

export type AsyncConfigurationState<Options extends AzaJsonAsyncOverrides = AzaJsonAsyncOverrides> =
  {
    readonly options: AzaJsonParserSettings;
    readonly settings: Options;
    readonly prepare: (options?: AzaJsonAsyncOverrides) => Planned;
    readonly execute: (
      operation: WholeRequest,
      input: AzaJsonInput,
      planned: Planned,
      release?: () => void,
    ) => AsyncGenerator<unknown, void, undefined>;
    readonly close: (this: void) => AzaJsonResult<undefined, never>;
  };

export class AsyncConfiguration<Options extends AzaJsonAsyncOverrides = AzaJsonAsyncOverrides> {
  // Recognition must not inspect caller option getters or pull task-signal joining into free calls.
  #state: AsyncConfigurationState<Options>;
  readonly close: (this: void) => AzaJsonResult<undefined, never>;

  private constructor(state: AsyncConfigurationState<Options>) {
    this.#state = state;
    this.close = state.close;
  }

  /** @internal */
  static create<Options extends AzaJsonAsyncOverrides>(
    state: AsyncConfigurationState<Options>,
  ): AzaJsonAsyncParser<Options> {
    const parser = new AsyncConfiguration(state);
    // Disposal setup belongs to explicit construction, never module initialization.
    const configured = Object.assign(parser, {
      [Symbol.dispose](): void {
        parser.close();
      },
    });
    Object.freeze(configured);
    return configured;
  }

  get options(): AzaJsonParserSettings {
    return this.#state.options;
  }

  /** @internal */
  static is(value: object): value is AsyncConfiguration {
    return #state in value;
  }
  /** @internal */
  static state(parser: AsyncConfiguration): AsyncConfigurationState {
    return parser.#state;
  }
}

export type AzaJsonAsyncParser<Options extends AzaJsonAsyncOverrides = AzaJsonAsyncOverrides> =
  AsyncConfiguration<Options> & Disposable;

export const isAsyncParser = (value: unknown): value is AzaJsonAsyncParser =>
  typeof value === "object" && value !== null && AsyncConfiguration.is(value);
