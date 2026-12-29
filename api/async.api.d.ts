// Generated from shipped declarations; review changes with bun run api:update.
declare const ANY: unique symbol;
declare const ANY_DEPTH: unique symbol;
declare class AsyncConfiguration<Options extends AzaJsonAsyncOverrides = AzaJsonAsyncOverrides> {
  #private;
  readonly close: (this: void) => AzaJsonResult<undefined, never>;
  private constructor();
  get options(): AzaJsonParserSettings;
}
declare type AsyncParseOutcome<O extends AzaJsonAsyncOverrides, F = never> = AzaJsonParseOutcome<
  O,
  AzaJsonAsyncFailure | F | CompletedCleanupFailure<AzaJsonParseOutcome<O>>
>;
declare type AsyncRepairOutcome<O extends AzaJsonAsyncOverrides, F = never> = AzaJsonRepairOutcome<
  O,
  AzaJsonAsyncRepairFailure | F | CompletedCleanupFailure<AzaJsonRepairOutcome<O>>
>;
declare type AsyncSpanOutcome<O extends AzaJsonAsyncOverrides, F = never> = AzaJsonSpanOutcome<
  O,
  AzaJsonAsyncFailure | F | CompletedCleanupFailure<AzaJsonSpanOutcome<O>>
>;
export declare const auto: AzaJsonAutoExecution;
declare type AzaJson = unknown;
export declare type AzaJsonAbortedFailure = {
  readonly kind: "aborted";
  readonly reason: unknown;
  readonly recovered?: AzaJsonRecovery;
};
export declare type AzaJsonAsyncExecution =
  | AzaJsonAutoExecution
  | AzaJsonCooperativeExecution
  | AzaJsonWorkerExecution;
export declare type AzaJsonAsyncFailure = WithCleanupFailure<
  | AzaJsonParseFailure
  | AzaJsonAbortedFailure
  | AzaJsonSchedulingFailure
  | AzaJsonSignalFailure
  | AzaJsonExecutionUnavailableFailure
>;
export declare type AzaJsonAsyncOptions = AzaJsonParserOptions & {
  readonly execution: AzaJsonAsyncExecution;
  readonly signal?: AzaJsonStopSignal;
};
export declare type AzaJsonAsyncOverrides = AzaJsonParserOptions & {
  readonly execution?: AzaJsonAsyncExecution;
  readonly signal?: AzaJsonStopSignal;
};
export declare type AzaJsonAsyncParser<
  Options extends AzaJsonAsyncOverrides = AzaJsonAsyncOverrides,
> = AsyncConfiguration<Options> & Disposable;
export declare type AzaJsonAsyncRepairFailure = WithCleanupFailure<
  | AzaJsonRepairFailure
  | AzaJsonAbortedFailure
  | AzaJsonSchedulingFailure
  | AzaJsonSignalFailure
  | AzaJsonExecutionUnavailableFailure
>;
export declare type AzaJsonAutoExecution = {
  readonly feature: "execution";
  readonly kind: "auto";
};
declare type AzaJsonCleanupFailure = {
  kind: "cleanup-failed";
  cause: unknown;
  recovered?: undefined;
};
declare type AzaJsonCompleted<R> = R extends {
  readonly ok: true;
}
  ? R & AzaJsonCompletion
  : R;
declare type AzaJsonCompletion = (
  | {
      readonly complete: true;
      readonly cut?: undefined;
    }
  | {
      readonly complete: false;
      readonly cut: AzaJsonCut;
    }
) & {
  readonly limited?: readonly AzaJsonLimited[];
};
export declare type AzaJsonCooperativeExecution = {
  readonly feature: "execution";
  readonly kind: "cooperative";
};
declare type AzaJsonCut = {
  readonly path: AzaJsonSourcePath;
  readonly kind: AzaJsonCutKind;
  readonly text?: string;
};
declare type AzaJsonCutKind = "string" | "number" | "missing" | "discarded" | "between" | "literal";
declare type AzaJsonDangerousKeyPolicy = "drop" | "keep" | "reject";
declare type AzaJsonDiagnostics = {
  repairs: readonly AzaJsonRepair[];
  errors: readonly AzaJsonParseError[];
  counts: {
    repairs: number;
    errors: number;
  };
  entriesComplete: boolean;
  scanComplete: boolean;
  scope: "all" | "selected";
  confidence: number;
  laterValues: readonly AzaJsonSpan[];
};
declare type AzaJsonDiagnosticsFeature = {
  <Settings extends AzaJsonDiagnosticsSettings>(
    settings: Exact<Settings, AzaJsonDiagnosticsSettings>,
  ): AzaJsonDiagnosticsFeature;
  readonly feature: "diagnostics";
  readonly maxEntries: number;
  readonly scope: "all" | "selected" | undefined;
};
declare type AzaJsonDiagnosticsSettings = {
  readonly maxEntries?: number;
  readonly scope?: "all" | "selected";
};
declare type AzaJsonErrorKind =
  | "depth-budget"
  | "dangerous-key"
  | "invalid-utf8"
  | "unparsable-span";
export declare type AzaJsonExecutionUnavailableFailure = {
  readonly kind: "execution-unavailable";
  readonly execution: "worker";
  readonly reason: WorkerFailure | "unsupported";
  readonly message: string;
  readonly recovered?: AzaJsonRecovery;
  readonly cause?: AzaJsonRepairFailure | AzaJsonAbortedFailure | AzaJsonSignalFailure;
};
declare type AzaJsonIndexRange = {
  readonly kind: "index-range";
  matches(index: number): boolean;
  toJSON(): {
    readonly from: number;
    readonly to: number | null;
  };
};
declare type AzaJsonInput = string | Uint8Array;
declare type AzaJsonKeyMatch = {
  readonly kind: "key-match";
  readonly test: AzaJsonKeyTest;
  matches(text: string): boolean;
  toJSON(): AzaJsonKeyTest;
};
declare type AzaJsonKeyTest =
  | {
      readonly contains: string;
    }
  | {
      readonly prefix: string;
    }
  | {
      readonly suffix: string;
    };
declare type AzaJsonLimitCut = "depth-cut" | "scalar-cut" | "replay-cut" | "retained-cut";
declare type AzaJsonLimited = {
  readonly kind: AzaJsonLimitCut;
  readonly path: AzaJsonSourcePath;
  readonly at: AzaJsonPosition;
};
declare type AzaJsonLocationsFeature = {
  readonly feature: "locations";
};
declare type AzaJsonManyOutcome<
  O extends AzaJsonParserOptions = AzaJsonParserOptions,
  F = never,
> = AzaJsonShaped<
  AzaJsonCompleted<
    AzaJsonResult<AzaJsonSelected<O, AzaJson, AzaJsonMatch>, AzaJsonParseFailure | F>
  >,
  O
>;
declare type AzaJsonMatch<T = AzaJson> = {
  readonly value: T;
  readonly path: AzaJsonSourcePath;
  readonly valueIndex: number;
  readonly span: AzaJsonSpan;
  readonly selectors: readonly number[];
};
declare type AzaJsonParseError = {
  kind: AzaJsonErrorKind;
  valueIndex: number;
  path: AzaJsonSourcePath;
  at: AzaJsonPosition;
  line: number;
  column: number;
  context: string;
  refused?: AzaJsonSwitchableRepair | undefined;
};
declare type AzaJsonParseFailure =
  | {
      kind: "invalid-input";
      received: string;
      recovered?: AzaJsonRecovery;
      cause?: Exclude<
        AzaJsonParseFailure,
        {
          kind: "invalid-input";
        }
      >;
    }
  | {
      kind: "no-json-found";
      recovered?: undefined;
    }
  | {
      kind: "no-match";
      expected: "object";
      requiredKeys: readonly string[];
      recovered?: AzaJsonRecovery;
    }
  | {
      kind: "policy-refused";
      issue: AzaJsonParseError;
      recovered?: AzaJsonRecovery;
    }
  | {
      kind: "limit-reached";
      resource: "buffer" | "depth" | "errors" | "scalar" | "retained" | "unread";
      limit: number;
      at?: AzaJsonPosition;
      recovered?: AzaJsonRecovery;
    };
declare type AzaJsonParseOutcome<
  O extends AzaJsonParserOptions = AzaJsonParserOptions,
  F = never,
> = AzaJsonShaped<
  First<
    AzaJsonCompleted<
      AzaJsonResult<AzaJsonSelected<O, AzaJson, readonly AzaJsonMatch[]>, AzaJsonParseFailure | F>
    >
  >,
  O
>;
declare type AzaJsonParserClosedFailure = {
  kind: "parser-closed";
  recovered?: undefined;
};
declare type AzaJsonParserOptions = {
  allowComments?: boolean;
  allowSingleQuotes?: boolean;
  allowTrailingComma?: boolean;
  allowUnquotedKeys?: boolean;
  allowJavaScript?: boolean;
  repairBroken?: boolean;
  recover?: Readonly<Partial<Record<AzaJsonSwitchableRepair, boolean>>>;
  maxErrors?: number | null;
  diagnostics?: false | AzaJsonDiagnosticsFeature;
  locations?: false | AzaJsonLocationsFeature;
  safeText?: false | AzaJsonSafeTextFeature;
  exactNumbers?: boolean;
  keepScriptEscapes?: boolean;
  builtinParsers?: boolean;
  cutSuffix?: boolean | string;
  maxBuffer?: number | null;
  maxDepth?: number | null;
  failFast?: boolean;
  onDangerousKey?: AzaJsonDangerousKeyPolicy;
  nullPrototype?: boolean;
  customDangerousKeys?: readonly string[];
  maxScalar?: number | null;
  maxRetained?: number | null;
  select?: false | AzaJsonSelectFeature<false>;
  skip?: false | AzaJsonSkipFeature;
  objectOnly?: boolean;
  requiredKeys?: readonly string[];
};
declare type AzaJsonParserSettings = Readonly<{
  [K in Exclude<keyof AzaJsonParserOptions, "recover" | "cutSuffix" | FeatureKey>]-?: NonNullable<
    AzaJsonParserOptions[K]
  >;
}> & {
  readonly cutSuffix: string;
  readonly recover: Readonly<Record<AzaJsonSwitchableRepair, boolean>>;
  readonly diagnostics: false | AzaJsonDiagnosticsFeature;
  readonly locations: boolean;
  readonly safeText: false | AzaJsonSafeTextFeature;
  readonly occurrences: boolean;
  readonly fragments: boolean;
};
declare type AzaJsonPathSegment =
  | string
  | number
  | typeof ANY
  | typeof ANY_DEPTH
  | AzaJsonIndexRange
  | AzaJsonKeyMatch
  | AzaJsonValueMatch;
declare type AzaJsonPosition = {
  offset: number;
  unit: "utf16" | "byte";
  chunk?: number;
};
declare type AzaJsonRecovery = {
  readonly value: AzaJson;
} & AzaJsonCompletion;
declare type AzaJsonRepair = {
  kind: AzaJsonRepairKind;
  at: AzaJsonPosition;
  path: AzaJsonSourcePath;
  valueIndex: number;
};
declare type AzaJsonRepairFailure = AzaJsonParseFailure;
declare type AzaJsonRepairKind =
  | "unclosed-string"
  | "missing-quote"
  | "guessed-string-end"
  | "unclosed-object"
  | "unclosed-array"
  | "trailing-comma"
  | "missing-comma"
  | "missing-colon"
  | "missing-brackets"
  | "escaped-delimiter"
  | "non-json-whitespace"
  | "single-quote"
  | "unquoted-key"
  | "quote-mismatch"
  | "string-concatenation"
  | "foreign-quote"
  | "doubled-quote"
  | "unescaped-quote"
  | "javascript-escape"
  | "ellipsis-removed"
  | "wrapper-call"
  | "tuple"
  | "members-in-array"
  | "premature-close"
  | "bracket-mismatch"
  | "comment-removed"
  | "non-json-literal"
  | "literal-case"
  | "null-alias"
  | "invalid-escape"
  | "extra-colon"
  | "unquoted-string"
  | "unquoted-root-string"
  | "invalid-number"
  | "leading-dot-number"
  | "trailing-dot-number"
  | "leading-plus-number"
  | "hex-number"
  | "binary-number"
  | "octal-number"
  | "numeric-separator"
  | "leading-zero-number"
  | "bom-removed"
  | "duplicate-key"
  | "dangerous-key"
  | "unsafe-text"
  | "dropped-member"
  | "depth-cut"
  | "scalar-cut"
  | "replay-cut"
  | "retained-cut"
  | "schema-key-alias"
  | "schema-key-typo"
  | "schema-number-cast"
  | "schema-extra-key"
  | "schema-candidate";
declare type AzaJsonRepairOutcome<
  O extends AzaJsonParserOptions = AzaJsonParserOptions,
  F = never,
> = AzaJsonShaped<
  First<
    AzaJsonCompleted<
      AzaJsonResult<
        AzaJsonSelected<O, string, readonly AzaJsonMatch<string>[]>,
        AzaJsonRepairFailure | F
      >
    >
  >,
  O
>;
declare type AzaJsonReportable<R, D> = [D] extends [AzaJsonDiagnosticsFeature]
  ? AzaJsonReported<R>
  : [D] extends [false | undefined]
    ? R
    : R & {
        readonly diagnostics?: AzaJsonDiagnostics;
      };
declare type AzaJsonReported<R> = R & {
  readonly diagnostics: AzaJsonDiagnostics;
};
declare type AzaJsonResult<T, F> =
  | {
      readonly ok: true;
      readonly value: T;
    }
  | {
      readonly ok: false;
      readonly failure: F;
    };
declare type AzaJsonSafeTextFeature = {
  readonly feature: "safeText";
};
export declare type AzaJsonSchedulingFailure = {
  readonly kind: "scheduling-failed";
  readonly cause: unknown;
  readonly cleanupFailure?: AzaJsonCleanupFailure;
  readonly recovered?: AzaJsonRecovery;
};
declare type AzaJsonSelected<O, Whole, Matched> = [OptionOf<O, "select">] extends [
  false | undefined,
]
  ? Whole
  : [OptionOf<O, "select">] extends [AzaJsonSelectFeature]
    ? Matched
    : Whole | Matched;
declare type AzaJsonSelectFeature<
  Fragments extends boolean | AzaJsonSourceFragmentsFeature =
    | boolean
    | AzaJsonSourceFragmentsFeature,
> = {
  readonly feature: "select";
  readonly paths: readonly AzaJsonSelectorPath[];
  readonly occurrences: boolean;
  readonly fragments: Fragments;
};
declare type AzaJsonSelectorPath = readonly AzaJsonPathSegment[];
declare type AzaJsonShaped<
  R,
  O extends {
    diagnostics?: false | AzaJsonDiagnosticsFeature;
    locations?: false | AzaJsonLocationsFeature;
  },
> = AzaJsonReportable<Located<R, OptionOf<O, "locations">>, OptionOf<O, "diagnostics">>;
export declare type AzaJsonSignalFailure = {
  readonly kind: "signal-failed";
  readonly cause: unknown;
  readonly recovered?: AzaJsonRecovery;
  readonly cleanupFailure?: AzaJsonCleanupFailure;
};
declare type AzaJsonSkipFeature = {
  readonly feature: "skip";
  readonly paths: readonly AzaJsonSelectorPath[];
};
declare type AzaJsonSourceFragmentsFeature = {
  readonly feature: "source-fragments";
};
declare type AzaJsonSourcePath = readonly (string | number)[];
declare type AzaJsonSpan = {
  start: AzaJsonPosition;
  end: AzaJsonPosition;
};
declare type AzaJsonSpanOutcome<
  O extends AzaJsonParserOptions = AzaJsonParserOptions,
  F = never,
> = AzaJsonReportable<
  First<
    AzaJsonResult<
      AzaJsonSelected<O, AzaJsonSpan, readonly AzaJsonMatch<AzaJsonSpan>[]>,
      AzaJsonParseFailure | F
    >
  >,
  OptionOf<O, "diagnostics">
>;
declare type AzaJsonStopSignal = {
  readonly aborted: boolean;
  readonly reason?: unknown;
  addEventListener?(
    type: "abort",
    listener: () => void,
    options: {
      once: true;
    },
  ): void;
  removeEventListener?(type: "abort", listener: () => void): void;
};
declare type AzaJsonSwitchableRepair = Exclude<
  AzaJsonRepairKind,
  "dangerous-key" | "unsafe-text" | AzaJsonLimitCut
>;
declare type AzaJsonValueMatch = {
  readonly kind: "value-match";
  readonly test: AzaJsonValueTest;
  matches(text: string): boolean;
  toJSON(): {
    readonly value: AzaJsonValueTest;
  };
};
declare type AzaJsonValueTest =
  | AzaJsonKeyTest
  | {
      readonly equals: string;
    };
declare type AzaJsonViewFeature<Mode extends AzaJsonViewMode = AzaJsonViewMode> = {
  readonly feature: "view";
  readonly mode: Mode;
};
declare type AzaJsonViewMode = (typeof VIEW_MODES)[number];
export declare type AzaJsonWorkerExecution = {
  readonly feature: "execution";
  readonly kind: "worker";
};
declare type CompletedCleanupFailure<Outcome> = AzaJsonCleanupFailure & {
  readonly completed: Extract<
    Outcome,
    {
      readonly ok: true;
    }
  >;
};
export declare const cooperative: AzaJsonCooperativeExecution;
declare type Exact<O, A> = O &
  ([Exclude<OptionKeys<O>, keyof A>] extends [never]
    ? [MisspeltKinds<O>] extends [never]
      ? [FragmentView<O>] extends [never]
        ? O extends undefined | null
          ? O
          : O & A
        : {
            readonly view: never;
          }
      : {
          readonly recover: {
            readonly [K in MisspeltKinds<O>]: never;
          };
        }
    : Record<Exclude<OptionKeys<O>, keyof A>, never>);
declare type FeatureKey = keyof PublicFeatureValue;
export declare function findJsonSpanAsync<
  O extends AzaJsonAsyncOverrides,
  C extends AzaJsonAsyncOverrides | undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonAsyncParser<O>,
  options: Exact<C, AzaJsonAsyncOverrides>,
): Promise<AsyncSpanOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export declare function findJsonSpanAsync<
  O extends AzaJsonAsyncOverrides,
  C extends AzaJsonAsyncOverrides | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonAsyncParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonAsyncOverrides>,
): Promise<AsyncSpanOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export declare function findJsonSpanAsync<O extends AzaJsonAsyncOptions>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonAsyncOptions>,
): Promise<AsyncSpanOutcome<O>>;
declare type First<R> = R extends {
  readonly ok: true;
}
  ? R & {
      readonly more?: true;
    }
  : R;
declare type FragmentView<O> = O extends {
  select: AzaJsonSelectFeature<true | AzaJsonSourceFragmentsFeature>;
  view: AzaJsonViewFeature;
}
  ? "view"
  : never;
export declare function initAsyncParser<O extends AzaJsonAsyncOptions>(
  options: Exact<O, AzaJsonAsyncOptions>,
): AzaJsonAsyncParser<O>;
declare type Located<R, L> = R extends {
  ok: true;
}
  ? [L] extends [AzaJsonLocationsFeature]
    ? R & {
        readonly span: AzaJsonSpan;
      }
    : [L] extends [false | undefined]
      ? R
      : R & {
          readonly span?: AzaJsonSpan;
        }
  : R;
declare type MisspeltKinds<O> = O extends {
  readonly recover?: infer R;
}
  ? MisspeltRecovery<R>
  : never;
declare type MisspeltRecovery<R> = R extends undefined
  ? never
  : string extends keyof R
    ? never
    : Exclude<keyof R, AzaJsonSwitchableRepair>;
declare type OptionKeys<O> = O extends undefined | null ? never : keyof O;
declare type OptionOf<O, K extends string> = O extends O
  ? K extends keyof O
    ? O[K]
    : undefined
  : never;
declare type Overridden<O extends AzaJsonParserOptions, C> = O extends unknown
  ? OverrideMember<O, C>
  : never;
declare type OverrideMember<O, C> = C extends object
  ? Omit<O, keyof C> & {
      [K in keyof C]: Record<never, never> extends Pick<C, K>
        ? Exclude<C[K] | (K extends keyof O ? O[K] : never), undefined>
        : C[K];
    }
  : O;
export declare function parseAsync<
  O extends AzaJsonAsyncOverrides,
  C extends AzaJsonAsyncOverrides | undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonAsyncParser<O>,
  options: Exact<C, AzaJsonAsyncOverrides>,
): Promise<AsyncParseOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export declare function parseAsync<
  O extends AzaJsonAsyncOverrides,
  C extends AzaJsonAsyncOverrides | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonAsyncParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonAsyncOverrides>,
): Promise<AsyncParseOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export declare function parseAsync<O extends AzaJsonAsyncOptions>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonAsyncOptions>,
): Promise<AsyncParseOutcome<O>>;
export declare function parseManyAsync<
  O extends AzaJsonAsyncOverrides,
  C extends AzaJsonAsyncOverrides | undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonAsyncParser<O>,
  options: Exact<C, AzaJsonAsyncOverrides>,
): AsyncGenerator<
  AzaJsonManyOutcome<
    Overridden<O, C>,
    AzaJsonAsyncFailure | AzaJsonCleanupFailure | AzaJsonParserClosedFailure
  >,
  void,
  undefined
>;
export declare function parseManyAsync<
  O extends AzaJsonAsyncOverrides,
  C extends AzaJsonAsyncOverrides | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonAsyncParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonAsyncOverrides>,
): AsyncGenerator<
  AzaJsonManyOutcome<
    Overridden<O, C>,
    AzaJsonAsyncFailure | AzaJsonCleanupFailure | AzaJsonParserClosedFailure
  >,
  void,
  undefined
>;
export declare function parseManyAsync<O extends AzaJsonAsyncOptions>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonAsyncOptions>,
): AsyncGenerator<
  AzaJsonManyOutcome<O, AzaJsonAsyncFailure | AzaJsonCleanupFailure>,
  void,
  undefined
>;
declare type PublicFeatureValue = {
  diagnostics: AzaJsonDiagnosticsFeature;
  locations: AzaJsonLocationsFeature;
  safeText: AzaJsonSafeTextFeature;
  select: AzaJsonSelectFeature;
  skip: AzaJsonSkipFeature;
};
export declare function repairAsync<
  O extends AzaJsonAsyncOverrides,
  C extends AzaJsonAsyncOverrides | undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonAsyncParser<O>,
  options: Exact<C, AzaJsonAsyncOverrides>,
): Promise<AsyncRepairOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export declare function repairAsync<
  O extends AzaJsonAsyncOverrides,
  C extends AzaJsonAsyncOverrides | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonAsyncParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonAsyncOverrides>,
): Promise<AsyncRepairOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export declare function repairAsync<O extends AzaJsonAsyncOptions>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonAsyncOptions>,
): Promise<AsyncRepairOutcome<O>>;
declare const VIEW_MODES: readonly ["shared", "owned", "live"];
declare type WithCleanupFailure<Failure> = Failure & {
  readonly cleanupFailure?: AzaJsonCleanupFailure;
};
export declare const worker: AzaJsonWorkerExecution;
declare type WorkerFailure = "failed" | "unsupported";
export {};
