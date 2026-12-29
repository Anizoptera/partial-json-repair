// Generated from shipped declarations; review changes with bun run api:update.
export declare const ANY: unique symbol;
export declare const ANY_DEPTH: unique symbol;
export declare type AzaJson = unknown;
declare type AzaJsonAbortedFailure = {
  readonly kind: "aborted";
  readonly reason: unknown;
  readonly recovered?: AzaJsonRecovery;
};
export declare type AzaJsonBigIntConversionFailure =
  | {
      kind: "not-integer";
    }
  | {
      kind: "digits-exceeded";
      digits: number;
      maxDigits: number;
    };
export declare type AzaJsonChunkSource =
  | AsyncIterable<string | Uint8Array>
  | Iterable<string | Uint8Array>
  | {
      getReader(): {
        read(): Promise<{
          done: boolean;
          value?: string | Uint8Array | undefined;
        }>;
        cancel?(reason?: unknown): Promise<void>;
        releaseLock(): void;
        readonly closed?: Promise<unknown>;
      };
    };
export declare type AzaJsonCleanupFailure = {
  kind: "cleanup-failed";
  cause: unknown;
  recovered?: undefined;
};
export declare type AzaJsonCloseFailure = (
  | AzaJsonCleanupFailure
  | AzaJsonSignalFailure
  | {
      kind: "aborted";
      reason: unknown;
    }
) & {
  readonly cleanupFailure?: AzaJsonCleanupFailure;
};
export declare type AzaJsonCompleted<R> = R extends {
  readonly ok: true;
}
  ? R & AzaJsonCompletion
  : R;
export declare type AzaJsonCompletion = (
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
export declare type AzaJsonConfigurationFailure = {
  kind: "invalid-options";
  field: string;
  reason:
    | "object"
    | "unknown"
    | "boolean"
    | "policy"
    | "string-array"
    | "positive-integer"
    | "pacing"
    | "normalization-rule"
    | "limit"
    | "scope"
    | "view"
    | "execution"
    | "cut-suffix"
    | "selector"
    | "skip-tail"
    | "import-required"
    | "fragments-stream"
    | "root-filter"
    | "fragments-view"
    | "parse-option-on-stream"
    | "metrics-report"
    | "function"
    | "signal";
};
export declare type AzaJsonCustomParser = (text: string) => unknown;
export declare type AzaJsonCut = {
  readonly path: AzaJsonSourcePath;
  readonly kind: AzaJsonCutKind;
  readonly text?: string;
};
export declare type AzaJsonCutKind =
  | "string"
  | "number"
  | "missing"
  | "discarded"
  | "between"
  | "literal";
export declare type AzaJsonDangerousKeyPolicy = "drop" | "keep" | "reject";
export declare type AzaJsonDecodedFragmentsFeature = {
  readonly feature: "decoded-fragments";
};
export declare type AzaJsonDeparture = {
  readonly path: AzaJsonSourcePath;
  readonly kind: AzaJsonDepartureKind;
  readonly valueIndex: number;
};
export declare type AzaJsonDepartureKind =
  | "missing"
  | "not-allowed"
  | "type"
  | "enum"
  | "const"
  | "no-branch"
  | "several-branches";
export declare type AzaJsonDiagnostics = {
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
export declare type AzaJsonDiagnosticsFeature = {
  <Settings extends AzaJsonDiagnosticsSettings>(
    settings: Exact<Settings, AzaJsonDiagnosticsSettings>,
  ): AzaJsonDiagnosticsFeature;
  readonly feature: "diagnostics";
  readonly maxEntries: number;
  readonly scope: "all" | "selected" | undefined;
};
export declare type AzaJsonDiagnosticsSettings = {
  readonly maxEntries?: number;
  readonly scope?: "all" | "selected";
};
export declare type AzaJsonEncodingFailure =
  | AzaJsonNonJsonValueFailure
  | {
      kind: "cycle";
      path: AzaJsonSourcePath;
    }
  | {
      kind: "accessor";
      path: AzaJsonSourcePath;
    }
  | {
      kind: "invalid-value";
      path: AzaJsonSourcePath;
      cause: unknown;
    }
  | {
      kind: "limit-reached";
      resource: "output";
      limit: number;
    };
export declare type AzaJsonEncodingIssue = Exclude<
  AzaJsonEncodingFailure,
  {
    kind: "limit-reached";
  }
>;
export declare type AzaJsonErrorKind =
  | "depth-budget"
  | "dangerous-key"
  | "invalid-utf8"
  | "unparsable-span";
declare class AzaJsonExactNumber {
  readonly text: string;
  private readonly brand;
  constructor(text: string);
  toNumber<
    Options extends
      | {
          allowRounding?: boolean;
        }
      | undefined,
  >(
    options: Exact<
      Options,
      {
        allowRounding?: boolean;
      }
    >,
  ): AzaJsonResult<number, AzaJsonNumberConversionFailure>;
  toNumber<
    Options extends {
      allowRounding?: boolean;
    } = never,
  >(
    options?: Exact<
      NoInfer<Options>,
      {
        allowRounding?: boolean;
      }
    >,
  ): AzaJsonResult<number, AzaJsonNumberConversionFailure>;
  toBigInt<
    Options extends {
      maxDigits: number;
    },
  >(
    options: Exact<
      Options,
      {
        maxDigits: number;
      }
    >,
  ): AzaJsonResult<bigint, AzaJsonBigIntConversionFailure>;
  toJSON(): unknown;
  toString(): string;
}
declare type AzaJsonExecutionUnavailableFailure = {
  readonly kind: "execution-unavailable";
  readonly execution: "worker";
  readonly reason: WorkerFailure | "unsupported";
  readonly message: string;
  readonly recovered?: AzaJsonRecovery;
  readonly cause?: AzaJsonRepairFailure | AzaJsonAbortedFailure | AzaJsonSignalFailure;
};
export declare type AzaJsonFailureKind = (
  | AzaJsonConfigurationFailure
  | AzaJsonParserClosedFailure
  | AzaJsonRepairFailure
  | AzaJsonStreamFailure
  | AzaJsonCloseFailure
  | AzaJsonEncodingFailure
  | AzaJsonNumberConversionFailure
  | AzaJsonBigIntConversionFailure
  | AzaJsonExecutionUnavailableFailure
  | AzaJsonSchedulingFailure
  | AzaJsonTryParsersFailure
)["kind"];
export declare type AzaJsonFit = {
  readonly kind: AzaJsonSchemaRepairKind;
  readonly path: AzaJsonSourcePath;
  readonly valueIndex: number;
};
export declare type AzaJsonFragment =
  | {
      readonly kind: "start";
      readonly id: number;
      readonly valueIndex: number;
      readonly path: AzaJsonSourcePath;
      readonly selectors: readonly number[];
      readonly scalar: "string" | "number" | "literal";
    }
  | {
      readonly kind: "data";
      readonly id: number;
      readonly text: string;
    }
  | {
      readonly kind: "end";
      readonly id: number;
      readonly span: AzaJsonSpan;
      readonly complete: boolean;
    };
export declare type AzaJsonIndexBounds = {
  readonly from?: number | null;
  readonly to?: number | null;
};
export declare type AzaJsonIndexRange = {
  readonly kind: "index-range";
  matches(index: number): boolean;
  toJSON(): {
    readonly from: number;
    readonly to: number | null;
  };
};
export declare type AzaJsonInput = string | Uint8Array;
export declare type AzaJsonKeyMatch = {
  readonly kind: "key-match";
  readonly test: AzaJsonKeyTest;
  matches(text: string): boolean;
  toJSON(): AzaJsonKeyTest;
};
export declare type AzaJsonKeyTest =
  | {
      readonly contains: string;
    }
  | {
      readonly prefix: string;
    }
  | {
      readonly suffix: string;
    };
export declare type AzaJsonLimitCut = "depth-cut" | "scalar-cut" | "replay-cut" | "retained-cut";
export declare type AzaJsonLimited = {
  readonly kind: AzaJsonLimitCut;
  readonly path: AzaJsonSourcePath;
  readonly at: AzaJsonPosition;
};
export declare type AzaJsonLiveReading<
  O extends AzaJsonStreamParserOptions = AzaJsonStreamParserOptions,
> = {
  readonly kind: "live";
  readonly outcome: AzaJsonSnapshotResult<O>;
};
export declare type AzaJsonLocationsFeature = {
  readonly feature: "locations";
};
export declare type AzaJsonManyOutcome<
  O extends AzaJsonParserOptions = AzaJsonParserOptions,
  F = never,
> = AzaJsonShaped<
  AzaJsonCompleted<
    AzaJsonResult<AzaJsonSelected<O, AzaJson, AzaJsonMatch>, AzaJsonParseFailure | F>
  >,
  O
>;
export declare type AzaJsonMatch<T = AzaJson> = {
  readonly value: T;
  readonly path: AzaJsonSourcePath;
  readonly valueIndex: number;
  readonly span: AzaJsonSpan;
  readonly selectors: readonly number[];
};
export declare type AzaJsonMetricsParser<O extends AzaJsonParserOptions = AzaJsonParserOptions> =
  AzaJsonParser<
    O & {
      diagnostics: AzaJsonDiagnosticsFeature;
    }
  > & {
    read(reset?: boolean): AzaJsonParseMetrics;
    reset(): void;
  };
export declare type AzaJsonNonJsonValueFailure = {
  kind: "non-json-value";
  valueKind:
    | "undefined"
    | "nan"
    | "infinity"
    | "bigint"
    | "function"
    | "symbol"
    | "non-plain-object";
  path: AzaJsonSourcePath;
};
export declare type AzaJsonNormalizationChange = {
  readonly path: AzaJsonSourcePath;
  readonly sources: readonly AzaJsonSourcePath[];
} & (
  | {
      readonly kind: "select" | "merge" | "wrong-shape" | "rule-cycle" | "convert";
    }
  | ({
      readonly kind: "conversion-failed";
    } & ConversionFailure)
);
export declare type AzaJsonNormalizationConversion =
  | SimpleConversion
  | AzaJsonNormalizationJson
  | {
      readonly kind: SimpleConversion;
    }
  | {
      readonly kind: "lookup";
      readonly values: Readonly<Record<string, string | number | boolean | null>>;
    }
  | {
      readonly kind: "scale";
      readonly from: readonly [number, number];
      readonly to: readonly [number, number];
    }
  | {
      readonly kind: "clamp";
      readonly min: number;
      readonly max: number;
    }
  | {
      readonly kind: "within";
      readonly min: number;
      readonly max: number;
    }
  | {
      readonly kind: "round";
      readonly mode: "nearest" | "floor" | "ceil";
    }
  | {
      readonly kind: "join";
      readonly separator: string;
    }
  | {
      readonly kind: "split";
      readonly separator: string | readonly string[];
    };
export declare type AzaJsonNormalizationJson = {
  readonly kind: "json";
  readonly [jsonConversionBrand]: true;
};
export declare type AzaJsonNormalizationPending = {
  readonly path: AzaJsonSourcePath;
  readonly state: "open" | "withheld";
};
export declare type AzaJsonNormalizationRule = {
  readonly from?:
    | string
    | {
        readonly root: string | AzaJsonSourcePath;
      }
    | readonly AzaJsonNormalizationSource[]
    | null
    | undefined;
} & (
  | {
      readonly kind?: "value" | null | undefined;
      readonly first?: null | undefined;
      readonly collect?: null | undefined;
      readonly fields?: null | undefined;
      readonly items?: null | undefined;
      readonly convert?:
        | AzaJsonNormalizationConversion
        | readonly AzaJsonNormalizationConversion[]
        | null
        | undefined;
    }
  | {
      readonly kind?: "object" | null | undefined;
      readonly first?: null | undefined;
      readonly collect?: null | undefined;
      readonly fields: Readonly<Record<string, AzaJsonNormalizationRule>>;
      readonly items?: null | undefined;
      readonly convert?: null | undefined;
    }
  | {
      readonly kind?: "array" | null | undefined;
      readonly first?: null | undefined;
      readonly collect?: null | undefined;
      readonly items: AzaJsonNormalizationRule;
      readonly fields?: null | undefined;
      readonly convert?: null | undefined;
    }
  | {
      readonly kind?: "first" | null | undefined;
      readonly first: readonly AzaJsonNormalizationRule[];
      readonly collect?: null | undefined;
      readonly fields?: null | undefined;
      readonly items?: null | undefined;
      readonly convert?: null | undefined;
    }
  | {
      readonly kind?: "collect" | null | undefined;
      readonly collect: readonly AzaJsonNormalizationRule[];
      readonly first?: null | undefined;
      readonly fields?: null | undefined;
      readonly items?: null | undefined;
      readonly convert?:
        | AzaJsonNormalizationConversion
        | readonly AzaJsonNormalizationConversion[]
        | null
        | undefined;
    }
);
export declare type AzaJsonNormalizationSource =
  | string
  | AzaJsonSourcePath
  | {
      readonly root: string | AzaJsonSourcePath;
    };
export declare type AzaJsonNormalized = {
  readonly present: boolean;
  readonly value: unknown;
  readonly pending: readonly AzaJsonNormalizationPending[];
  readonly open: readonly AzaJsonSourcePath[];
  readonly changes: readonly AzaJsonNormalizationChange[];
  readonly sourceCut?: AzaJsonCut;
};
export declare type AzaJsonNumberConversionFailure =
  | {
      kind: "overflow";
    }
  | {
      kind: "underflow";
    }
  | {
      kind: "inexact";
    };
export declare type AzaJsonParsedStream<
  O extends AzaJsonStreamParserOptions = AzaJsonStreamParserOptions,
> = AsyncIterableIterator<AzaJsonStreamItem<O>> & {
  close<Options extends TransportOptions | undefined | null>(
    options: Exact<Options, TransportOptions>,
  ): Promise<AzaJsonResult<undefined, AzaJsonCloseFailure>>;
  close<Options extends TransportOptions = never>(
    options?: Exact<NoInfer<Options>, TransportOptions> | null,
  ): Promise<AzaJsonResult<undefined, AzaJsonCloseFailure>>;
} & Viewed<OptionOf<O, "view">, O>;
export declare type AzaJsonParseError = {
  kind: AzaJsonErrorKind;
  valueIndex: number;
  path: AzaJsonSourcePath;
  at: AzaJsonPosition;
  line: number;
  column: number;
  context: string;
  refused?: AzaJsonSwitchableRepair | undefined;
};
export declare type AzaJsonParseFailure =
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
export declare type AzaJsonParseMetrics = {
  readonly parseAttempts: number;
  readonly parseSuccesses: number;
  readonly parseFailures: number;
  readonly parseDuration?: number;
  readonly repairs: Readonly<Record<AzaJsonRepairKind, number>>;
  readonly memory: Readonly<{
    bufferCleanups: number;
    bufferOverflows: number;
    maxBufferSize: number;
  }>;
  readonly security: Readonly<{
    blockedKeys: Readonly<Record<string, number>>;
    dangerousKeysBlocked: number;
  }>;
};
export declare type AzaJsonParseOutcome<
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
export declare type AzaJsonParser<Options extends AzaJsonParserOptions = AzaJsonParserOptions> =
  ParserConfiguration<Options> & Disposable;
export declare type AzaJsonParserClosedFailure = {
  kind: "parser-closed";
  recovered?: undefined;
};
export declare type AzaJsonParserOptions = {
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
export declare type AzaJsonParserSettings = Readonly<{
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
export declare type AzaJsonPartialValue =
  | {
      readonly kind: "absent";
    }
  | {
      readonly kind: "done";
      readonly value: AzaJson;
    }
  | {
      readonly kind: "string";
      readonly text: string;
    }
  | {
      readonly kind: "array";
      readonly items: readonly AzaJsonPartialValue[];
    }
  | {
      readonly kind: "object";
      readonly members: readonly (readonly [string, AzaJsonPartialValue])[];
    };
export declare type AzaJsonPathSegment =
  | string
  | number
  | typeof ANY
  | typeof ANY_DEPTH
  | AzaJsonIndexRange
  | AzaJsonKeyMatch
  | AzaJsonValueMatch;
export declare type AzaJsonPosition = {
  offset: number;
  unit: "utf16" | "byte";
  chunk?: number;
};
export declare type AzaJsonPreviewFeature<View extends AzaJsonViewFeature = AzaJsonViewFeature> = {
  readonly feature: "preview";
  readonly view: View;
};
export declare type AzaJsonProjected<R> = R extends {
  readonly diagnostics: AzaJsonDiagnostics;
}
  ? Omit<R, "diagnostics"> & {
      readonly diagnostics: AzaJsonProjectedDiagnostics;
    }
  : R extends {
        readonly diagnostics?: AzaJsonDiagnostics;
      }
    ? Omit<R, "diagnostics"> & {
        readonly diagnostics?: AzaJsonProjectedDiagnostics;
      }
    : R;
export declare type AzaJsonProjectedDiagnostics = AzaJsonDiagnostics & {
  readonly departures: readonly AzaJsonDeparture[];
  readonly fits: readonly AzaJsonFit[];
  readonly unrecognized: readonly AzaJsonUnrecognizedKeyword[];
};
export declare type AzaJsonProjectOptions = Omit<AzaJsonParserOptions, "select">;
export declare type AzaJsonProjectOutcome<O extends AzaJsonProjectOptions = AzaJsonProjectOptions> =
  AzaJsonProjected<AzaJsonParseOutcome<O & AzaJsonParserOptions>>;
export declare type AzaJsonRange = {
  min: number;
  max: number;
};
export declare type AzaJsonRecovery = {
  readonly value: AzaJson;
} & AzaJsonCompletion;
export declare type AzaJsonRepair = {
  kind: AzaJsonRepairKind;
  at: AzaJsonPosition;
  path: AzaJsonSourcePath;
  valueIndex: number;
};
export declare type AzaJsonRepairFailure = AzaJsonParseFailure;
export declare type AzaJsonRepairKind =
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
export declare type AzaJsonRepairOutcome<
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
export declare type AzaJsonReportable<R, D> = [D] extends [AzaJsonDiagnosticsFeature]
  ? AzaJsonReported<R>
  : [D] extends [false | undefined]
    ? R
    : R & {
        readonly diagnostics?: AzaJsonDiagnostics;
      };
export declare type AzaJsonReported<R> = R & {
  readonly diagnostics: AzaJsonDiagnostics;
};
export declare type AzaJsonResult<T, F> =
  | {
      readonly ok: true;
      readonly value: T;
    }
  | {
      readonly ok: false;
      readonly failure: F;
    };
export declare type AzaJsonSafeTextFeature = {
  readonly feature: "safeText";
};
declare type AzaJsonSchedulingFailure = {
  readonly kind: "scheduling-failed";
  readonly cause: unknown;
  readonly cleanupFailure?: AzaJsonCleanupFailure;
  readonly recovered?: AzaJsonRecovery;
};
export declare type AzaJsonSchema = object;
export declare type AzaJsonSchemaRepairKind = Extract<AzaJsonSwitchableRepair, `schema-${string}`>;
/**
 * What a verb hands back under the options it was given: the whole value when `select` is absent,
 * the matches when it is present, and either when `select` is only known at run time.
 */
export declare type AzaJsonSelected<O, Whole, Matched> = [OptionOf<O, "select">] extends [
  false | undefined,
]
  ? Whole
  : [OptionOf<O, "select">] extends [AzaJsonSelectFeature]
    ? Matched
    : Whole | Matched;
/**
 * The parts of each value to hand back, made by `select(paths, settings)`. Every verb then returns
 * matches — each with its path, root index and source span — rather than values, and nothing
 * outside a match is built. `Fragments` chooses recovered or source pieces, or complete matches.
 */
export declare type AzaJsonSelectFeature<
  Fragments extends boolean | AzaJsonSourceFragmentsFeature =
    | boolean
    | AzaJsonSourceFragmentsFeature,
> = {
  readonly feature: "select";
  readonly paths: readonly AzaJsonSelectorPath[];
  /**
   * Deliver matches as source occurrences, as soon as each closes, rather than once the root has
   * finished. Off, a match waits for its ancestors so that a later duplicate key replacing one of
   * them takes the match with it, exactly as it takes the value; on, every occurrence is delivered
   * — the replaced ones included — and a stream hands them out as they arrive.
   */
  readonly occurrences: boolean;
  /**
   * Deliver each selected scalar in pieces as it arrives — a `start`, the `data`, an `end` — and
   * release string content incrementally, so one selected string may exceed memory. `sourceFragments`
   * preserves scalar spelling without constructing its full value; decodedFragments keeps recovered content.
   * Stream verbs only; implies
   * `occurrences` and excludes `view`, since nothing is retained for a view to show.
   */
  readonly fragments: Fragments;
};
/** One `select` or `skip` entry: the segments from the root down, `[]` being the root itself. */
export declare type AzaJsonSelectorPath = readonly AzaJsonPathSegment[];
/** How matches arrive. `fragments` is for the stream verbs only, which its literal type enforces. */
export declare type AzaJsonSelectSettings = {
  readonly occurrences?: boolean;
  readonly fragments?: false | AzaJsonDecodedFragmentsFeature | AzaJsonSourceFragmentsFeature;
};
/**
 * The shape of every value a parse delivered: per path (array elements folded into `items`), how
 * often it occurred, its types, and the length ranges of its strings and arrays. Each delivered root
 * folds in and is released, so the summary holds the distinct paths plus one root at a time. Roots
 * accumulate into one summary, which is what a JSONL file needs.
 */
export declare type AzaJsonShape = {
  count: number;
  types: Partial<Record<AzaJsonShapeType, number>>;
  /** String length in UTF-16 units, over every string at this path. */
  stringLength?: AzaJsonRange;
  /** Item count, over every array at this path. */
  arrayLength?: AzaJsonRange;
  /** Object members by key; a null-prototype record, so `__proto__` is an ordinary key. */
  keys?: Record<string, AzaJsonShape>;
  items?: AzaJsonShape;
};
/** A summary values are added to as they arrive: one record of a stream at a time. */
export declare type AzaJsonShapeAccumulator = {
  /** Folds one outcome: its value, or a failure's recovered value; input with no JSON adds nothing. */
  add(outcome: AzaJsonShapeOutcome): void;
  /** The summary so far. Live: a later `add` changes it; `mergeShapes` makes an independent copy. */
  summary(): AzaJsonShapeSummary;
};
/**
 * A result's shape follows the options it was made with: the `diagnostics` feature puts the report
 * in the type, `false` or nothing leaves it out, and a value only known at run time makes it
 * optional. The `locations` feature adds the value's source `span` to a success.
 */
export declare type AzaJsonShaped<
  R,
  O extends {
    diagnostics?: false | AzaJsonDiagnosticsFeature;
    locations?: false | AzaJsonLocationsFeature;
  },
> = AzaJsonReportable<Located<R, OptionOf<O, "locations">>, OptionOf<O, "diagnostics">>;
export declare type AzaJsonShapeDamage = {
  /** Repairs and refusals over every summarised value. */
  readonly counts: {
    readonly repairs: number;
    readonly errors: number;
  };
  /**
   * The lowest `confidence` of any summarised value. The minimum, not the product: a product decays
   * with the number of records, so a long file clean but for one record would read as garbled,
   * while the worst record is the one a caller retries or inspects.
   */
  readonly confidence: number;
};
/**
 * Every parse option applies as it does to `parseMany`, because the summary describes exactly what
 * `parseMany` delivers with them: `select` summarises the selected values, root filters the roots
 * they keep, key policy the members it leaves.
 */
export declare type AzaJsonShapeOptions = AzaJsonParserOptions & {
  /**
   * Distinct paths kept in the summary, so an agent reading it gets a bounded answer (default 256,
   * about a screen). Paths past it are counted in `omitted`; the pass reads the whole input anyway.
   */
  readonly maxPaths?: number | null;
};
/**
 * The part of a parse outcome a summary reads. Structural, so an item of `parseMany`,
 * `parseManyAsync` or `parseStream` passes as it is; a stream preview has no `ok` and cannot be
 * passed, which is right, since a preview is revisable and would count a value twice.
 */
export declare type AzaJsonShapeOutcome =
  | {
      readonly ok: true;
      readonly value: unknown;
      readonly complete?: boolean | undefined;
      readonly diagnostics?: Report | undefined;
    }
  | {
      readonly ok: false;
      readonly failure: {
        readonly kind: string;
        readonly recovered?:
          | {
              readonly value: unknown;
            }
          | undefined;
      };
      readonly diagnostics?: Report | undefined;
    };
/**
 * A summary as a JSON Schema, for a caller who feeds the shape of found data to a validator, a code
 * generator or a model's structured output. It describes what was SEEN: `required` lists keys present
 * in every object at that path, `type` every type met there. Ranges are left out: a sample's lengths
 * are no rule, and a schema that turned them into `minLength`/`maxItems` would refuse the next record.
 * Its own module (HLD D5).
 */
export declare type AzaJsonShapeSchema = {
  type?: SchemaType | SchemaType[];
  properties?: Record<string, AzaJsonShapeSchema>;
  required?: string[];
  items?: AzaJsonShapeSchema;
};
/** What a shape summary found over every value added to it. */
export declare type AzaJsonShapeSummary = {
  /** One trie for all values: a JSONL file is summarised as one record shape. */
  readonly shape: AzaJsonShape;
  /** How many values were summarised. */
  readonly values: number;
  /**
   * Values not summarised because their path would have passed `maxPaths`, each counted with
   * everything inside it once; nothing is refused.
   */
  readonly omitted: number;
  /** Every value ended in the input; `false` when one was cut or recovery stopped. */
  readonly complete: boolean;
  /**
   * How much recovery the summarised values needed; present only when the outcomes carried a
   * report (the `diagnostics` option), so a caller can tell a summary of clean input from one of
   * repaired input without a second pass.
   */
  readonly damage?: AzaJsonShapeDamage;
};
/** `undefined` is a recovered JavaScript `undefined`: the value holds it, so the summary says so. */
export declare type AzaJsonShapeType =
  | "object"
  | "array"
  | "string"
  | "number"
  | "boolean"
  | "null"
  | "undefined";
/** A cancellation provider failed during subscription or observation. */
export declare type AzaJsonSignalFailure = {
  readonly kind: "signal-failed";
  readonly cause: unknown;
  readonly recovered?: AzaJsonRecovery;
  readonly cleanupFailure?: AzaJsonCleanupFailure;
};
/** Object members not to build, made by `skip(paths)`; works with or without `select`. */
export declare type AzaJsonSkipFeature = {
  readonly feature: "skip";
  readonly paths: readonly AzaJsonSelectorPath[];
};
/**
 * The root a stream is assembling, or has just delivered, at the moment of the call.
 *
 * `complete` is the root's finality, not the source's end. While the root is open, `cut` says
 * where the view stops: the slot of a string still arriving (`string`), an item the source started
 * that is held back until it finishes (`missing`, its characters in `text`), else the innermost open
 * container (`between`) — where a renderer puts its cursor.
 */
export declare type AzaJsonSnapshot<T = AzaJson> = {
  readonly value: T;
  readonly valueIndex: number;
} & AzaJsonCompletion;
/** A root the policy refused or a bound stopped. Any view of it is under `recovered`. */
export declare type AzaJsonSnapshotFailure = Extract<
  AzaJsonParseFailure,
  {
    kind: "policy-refused" | "limit-reached";
  }
>;
/**
 * The root in progress, or the last one delivered, as the configured view. `undefined` before any
 * root exists. A refused or stopped root is a failure with the view under `recovered`.
 */
export declare type AzaJsonSnapshotResult<
  O extends AzaJsonStreamParserOptions = AzaJsonStreamParserOptions,
> = AzaJsonResult<
  AzaJsonSnapshot<AzaJsonSelected<O, AzaJson, readonly AzaJsonMatch[]>> | undefined,
  AzaJsonSnapshotFailure
>;
/** Source pieces preserve spelling; only completion can identify the recovered scalar kind. */
export declare type AzaJsonSourceFragment =
  | Omit<
      Extract<
        AzaJsonFragment,
        {
          kind: "start";
        }
      >,
      "scalar"
    >
  | Extract<
      AzaJsonFragment,
      {
        kind: "data";
      }
    >
  | ({
      readonly kind: "end";
      readonly id: number;
      readonly span: AzaJsonSpan;
    } & (
      | {
          readonly scalar: "string" | "number" | "literal";
          readonly complete: boolean;
        }
      | {
          readonly scalar: "missing";
          readonly complete: false;
        }
    ));
/** Import this capability as `sourceFragments`; a string switch would retain its reader in select. */
export declare type AzaJsonSourceFragmentsFeature = {
  readonly feature: "source-fragments";
};
/** Where a value sits in its root: object keys and array indexes from the root down. */
export declare type AzaJsonSourcePath = readonly (string | number)[];
/** Half-open `[start, end)` in the source. */
export declare type AzaJsonSpan = {
  start: AzaJsonPosition;
  end: AzaJsonPosition;
};
/**
 * The value IS a location, so `locations` adds nothing here and only the report follows the options.
 * A span carries no completion facts: it locates the source, it is not a recovered value.
 */
export declare type AzaJsonSpanOutcome<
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
/**
 * A Standard JSON Schema object (Zod 4.2+, ArkType, Valibot through its converter): the part of
 * the standard this package reads. Typed structurally so no schema library is a dependency.
 */
export declare type AzaJsonStandardJsonSchema = {
  readonly "~standard": {
    readonly jsonSchema: {
      readonly input: (options: { readonly target: "draft-2020-12" }) => Record<string, unknown>;
    };
  };
};
/**
 * Structural rather than `AbortSignal`, so no DOM lib is pulled into an entry that must type-check
 * for every runtime. Event methods are optional: when present they wake a stalled read; polling
 * still serves smaller runtimes.
 */
export declare type AzaJsonStopSignal = {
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
/**
 * Failures a stream can deliver as items. `parser-closed` answers a stream asked of a released
 * parser; `stream-closed` answers feeding or ending a stream that already ended, or that a failure
 * stopped reading.
 */
export declare type AzaJsonStreamFailure =
  | AzaJsonParserClosedFailure
  | AzaJsonParseFailure
  | AzaJsonSignalFailure
  | AzaJsonSchedulingFailure
  /** The source, or a chunk it produced, is not a shape this package reads. */
  | {
      kind: "invalid-source";
      sourceKind: string;
      recovered?: AzaJsonRecovery;
      cleanupFailure?: AzaJsonCleanupFailure;
    }
  /**
   * The source threw. `recovered` is the root left open, closed under the recovery policy. A
   * cleanup that then failed as well rides along as `cleanupFailure`; it never replaces the cause.
   */
  | {
      kind: "source-failed";
      cause: unknown;
      recovered?: AzaJsonRecovery;
      cleanupFailure?: AzaJsonCleanupFailure;
    }
  /** The caller's signal fired. No end-of-input repair runs: the input did not end, it was stopped. */
  | (AzaJsonAbortedFailure & {
      cleanupFailure?: AzaJsonCleanupFailure;
    })
  /** The source finished normally and then refused to be released. `cause` is what it threw. */
  | AzaJsonCleanupFailure
  | {
      kind: "stream-closed";
      recovered?: undefined;
    }
  /**
   * Not terminal: `count` results that earlier `feed()` calls completed and nobody read were
   * dropped, oldest first, because holding them passed `maxRetained` (HLD: a caller who never reads
   * cannot grow memory without bound). It stands where they would have been delivered; the stream
   * goes on. Read what `feed()` returns, raise `maxRetained`, or set `failFast` to stop instead.
   */
  | {
      kind: "unread-dropped";
      count: number;
      limit: number;
      recovered?: undefined;
    }
  /** A `fragments` selection named a container. Fragments carry scalar content; select its scalars. */
  | {
      kind: "non-scalar-selection";
      path: AzaJsonSourcePath;
      recovered?: undefined;
    };
/**
 * One item from a stream drain: a value, a failed root, the terminal failure that ends the stream,
 * or a requested preview or terminal summary. These have `kind` and no `ok`, so `"kind" in item`
 * separates them from root outcomes. Under `select` the value is one
 * match, under `fragments` one fragment.
 */
export declare type AzaJsonStreamItem<
  O extends AzaJsonStreamParserOptions = AzaJsonStreamParserOptions,
> =
  | AzaJsonShaped<StreamResult<O>, O>
  | Summarised<OptionOf<O, "summary">>
  | Previewed<OptionOf<O, "preview">, O>;
/**
 * What a STREAM parser takes BEYOND the parse options. Named separately because these are the only
 * options a caller can still supply once the parse options are validated and fixed — which is what
 * `createStreamParser(parser, controls)` accepts, and why passing a parse option there is refused rather than ignored.
 *
 * Each shapes what the stream does from its first chunk, so each is declared when the stream is
 * built and none can change mid-stream. `view: sharedView` in particular switches on freezing every
 * container as it closes, so it cannot be decided later at `snapshot()` time.
 */
export declare type AzaJsonStreamOnlyOptions = {
  /** Host work and preview publication have different costs; tune either without changing scanner slices. */
  pacing?: AzaJsonStreamPacing | null;
  /**
   * Builds `snapshot()`. If neither a view nor previews are requested, no view is kept and the method is absent from the type.
   * `shared` hands out snapshots that share frozen finished branches and copy only the open
   * spine — O(depth + width of the open containers), and identity-stable where nothing changed, which is
   * what a diffing UI wants. Pull it once per rendered frame, not once per chunk: each pull copies the
   * open containers, so per-chunk pulls of a growing array cost quadratic time;
   * every value the stream delivers is then frozen too, since those are the branches being shared.
   * `owned` is a deep copy the caller may keep and modify; it costs the whole tree each time.
   */
  view?: AzaJsonViewFeature;
  /** Append one `summary` item after the last result: how many roots, and whether all was read. */
  summary?: boolean;
  /** Deliver revisable snapshots separately from completed values; STREAMING_PREVIEW supplies it. */
  preview?: false | AzaJsonPreviewFeature;
};
export declare type AzaJsonStreamOptions = AzaJsonStreamParserOptions & {
  /**
   * Stops the parse. Once it aborts, no further chunk is READ **and** a chunk already in hand is
   * not parsed either. The second half is the one an implementation gets wrong: breaking out of the
   * loop gives the first for free, so a test that only checks "no more chunks were pulled" passes
   * against code that still parsed the chunk it was holding.
   *
   * Cancellation yields an `aborted` failure carrying the signal's reason and available recovery,
   * unless an earlier source or terminal parser failure stays primary. A requested summary follows.
   */
  signal?: AzaJsonStopSignal;
};
/** Independent host-work and preview-publication targets; neither changes recovered data. */
export declare type AzaJsonStreamPacing = {
  readonly feature: "pacing";
};
/** Capture independent host-work and consumer-publication settings for reusable stream options. */
export declare type AzaJsonStreamPacingOptions = {
  readonly workMilliseconds?: number | null;
  readonly publicationMilliseconds?: number | null;
};
/**
 * A parser's scan state for ONE stream. Disposable, mutable, never shared.
 *
 * `feed` and `end` hand back LAZY drains: the chunk is taken at the call, the scan runs as the
 * drain is pulled, and one root is produced per pull. Every value is delivered exactly once: a drain
 * the caller skipped is finished by the next `feed`, `end` or `snapshot`, and its values lead the
 * next iteration read, counted against `maxRetained` meanwhile. Leaving a drain early with `break`
 * closes the stream, since the input it held can be neither replayed nor resumed.
 */
export declare type AzaJsonStreamParser<
  O extends AzaJsonStreamParserOptions = AzaJsonStreamParserOptions,
> = {
  /**
   * The items completed BY THIS CHUNK — preceded by any an earlier, unread `feed()` completed — one
   * per finished root, plus the terminal failure if a bound stopped the stream inside it. A consumer
   * accumulates; it is not a running total. After `end()`,
   * `close()` or a terminal failure, the one item is `stream-closed`.
   *
   * Bytes are accepted as well as text, and the incremental decode is owned HERE. A string-only API
   * hands every streaming caller the job of decoding per chunk, which corrupts any multi-byte
   * character split across a chunk boundary — silent data loss at the exact point a network read is
   * most likely to split. A leading BOM is stripped by the decoder.
   */
  feed(chunk: string | Uint8Array): IterableIterator<AzaJsonStreamItem<O>>;
  /**
   * Closes whatever the input left open and hands back only the TAIL: the root that was still
   * open, or `no-json-found` when the whole stream held no root, then the `summary` when one was
   * asked for, preceded by any values an unread `feed()` completed. Values already delivered are
   * never repeated. A second call is `stream-closed`.
   */
  end(): IterableIterator<AzaJsonStreamItem<O>>;
  /**
   * Stops the stream: later `feed` and `end` answer `stream-closed`, and the retained input is
   * released. Idempotent. A manual stream holds no source of its own, so there is nothing whose
   * cleanup could fail — the outcome is always success, and the type says so.
   */
  close(): AzaJsonResult<undefined, never>;
} & Viewed<OptionOf<O, "view">, O>;
/**
 * Everything a stream parser takes: the parse options plus the stream-only ones, and a `select`
 * that may stream its scalars as `fragments` — which only a stream can deliver.
 */
export declare type AzaJsonStreamParserOptions = Omit<AzaJsonParserOptions, "select"> &
  AzaJsonStreamOnlyOptions & {
    select?: false | AzaJsonSelectFeature;
  };
/** A revisable view, not another completed root; outcome uses the ordinary result envelope. */
export declare type AzaJsonStreamPreview<
  O extends AzaJsonStreamParserOptions = AzaJsonStreamParserOptions,
> = {
  readonly kind: PreviewKind<EffectiveView<OptionOf<O, "view">, OptionOf<O, "preview">>>;
  readonly outcome:
    | ({
        readonly ok: true;
      } & AzaJsonSnapshot<AzaJsonSelected<O, AzaJson, readonly AzaJsonMatch[]>>)
    | Extract<
        AzaJsonSnapshotResult<O>,
        {
          readonly ok: false;
        }
      >;
};
/**
 * One item after the last result of a stream, when `summary: true` asked for it. It has no `ok`,
 * so `"kind" in item` tells it from a result. `complete` is whether the whole source was examined;
 * `roots` counts every recognised root, refused ones included. `matches` counts delivered matches,
 * or started occurrences under `fragments`; `unmatched` lists the `select` indexes that never
 * produced one — not found in what was examined, which at an early stop says nothing about the
 * rest. Both are `0` and empty without `select`.
 */
export declare type AzaJsonStreamSummary = {
  readonly kind: "summary";
  readonly complete: boolean;
  readonly roots: number;
  readonly matches: number;
  readonly unmatched: readonly number[];
};
export declare type AzaJsonStringifyOptions = {
  /**
   * Output bound in UTF-16 code units. Unset, it is the largest string a host holds (2^29 units), so
   * only output no string could carry fails, typed instead of a host throw; any negative value or
   * `Infinity` removes it.
   */
  readonly maxOutput?: number | null;
  /**
   * Refuse at the first part JSON cannot spell instead of writing `null` there and listing it in
   * `replaced`. For a caller whose next step must not see a changed value.
   */
  readonly failFast?: boolean | null;
  /**
   * Writes the members of every object in this order, so equal values give equal text whatever order
   * they were built in: import `sortedKeys`, or pass your own comparison. Omitted, members keep
   * their own order.
   */
  readonly keyOrder?: ((left: string, right: string) => number) | null;
};
/**
 * `stringify`'s outcome. A part JSON cannot spell (a cycle, an accessor, NaN, a function...) is
 * written as `null` keeping its key or index, and listed in `replaced`, so one bad field never costs
 * the caller the whole document. `replaced` is present only when something was, like `limited` on a
 * parse outcome: text with a silent `null` would otherwise read exactly like the caller's value.
 */
export declare type AzaJsonStringifyResult =
  | {
      readonly ok: true;
      readonly value: string;
      readonly replaced?: readonly AzaJsonEncodingIssue[];
    }
  | {
      readonly ok: false;
      readonly failure: AzaJsonEncodingFailure;
    };
/**
 * Every repair a caller may govern individually.
 *
 * `dangerous-key` is the one exclusion, and excluding it is what keeps one behaviour under one
 * option: its policy is already richer than a disposition — `keep`, `drop` or `reject` under
 * `onDangerousKey` — so a second control here would be a second way to say the same thing, and the
 * two could disagree. The limit cuts (`depth-cut`, `scalar-cut`, `replay-cut`, `retained-cut`) are excluded for the same reason:
 * their limit and `failFast` already decide them, and turning one off could only mean failing,
 * which is `failFast`.
 */
export declare type AzaJsonSwitchableRepair = Exclude<
  AzaJsonRepairKind,
  "dangerous-key" | "unsafe-text" | AzaJsonLimitCut
>;
/** Backend source failures stay local; interrupted receipt retains its last fully applied update. */
export declare type AzaJsonTransferFailure = (
  | AzaJsonStreamFailure
  | {
      readonly kind: "invalid-transfer-value";
      readonly message: string;
      readonly cause?: unknown;
    }
) & {
  readonly lastUpdate?: {
    readonly value: unknown;
  };
};
/** A normalization can supply a value directly; parser deliveries keep their local failures. */
export declare type AzaJsonTransferInput =
  | AzaJsonStreamItem
  | {
      readonly ok: true;
      readonly value: unknown;
    };
/** Stop encoding or receipt without changing the recovered values. */
export declare type AzaJsonTransferOptions = {
  readonly signal?: AzaJsonStopSignal | null | undefined;
};
/** Encoding yields UTF-8 bytes; receipt yields protected values whose runtime shape callers narrow. */
export declare type AzaJsonTransferStream<Value> = AsyncIterableIterator<
  AzaJsonResult<Value, AzaJsonTransferFailure> & {
    readonly diagnostics?: AzaJsonDiagnostics;
  }
> &
  Pick<AzaJsonParsedStream<Record<never, never>>, "close">;
export declare type AzaJsonTryParsersFailure =
  | {
      readonly kind: "async-parser";
      readonly parserIndex: number;
    }
  | {
      readonly kind: "result-inspection-failed";
      readonly parserIndex: number;
      readonly cause: unknown;
    }
  | {
      readonly kind: "acceptance-failed";
      readonly parserIndex: number;
      readonly cause: unknown;
    }
  | {
      readonly kind: "parsers-exhausted";
      readonly attempts: number;
    };
export declare type AzaJsonTryParsersOptions<T = unknown> = {
  /** Accepts the first parsed value worth returning. Objects and arrays are accepted by default. */
  isResult?: (value: T) => boolean;
};
/**
 * Something in the schema this package did not understand: an unknown keyword, a `$ref` it cannot
 * resolve (remote or dangling), or a `$ref` loop that reads no input, which is cut. The rest of the
 * schema still applies; this only tells the caller what was ignored.
 */
export declare type AzaJsonUnrecognizedKeyword = {
  /** The keyword as written (`$ref` for references, `schema` for a node that is no object or boolean). */
  readonly keyword: string;
  /** The JSON Pointer of the schema object holding it. */
  readonly pointer: string;
  /** Its value as written. */
  readonly value: AzaJson;
};
/**
 * A `valueMatch` segment, only as a path's LAST step: the matched scalar's text must pass. Strings
 * test their decoded text; numbers, booleans and null their JavaScript spelling (`String(value)`,
 * which the Rust package reproduces). A tested path never matches a container or an unfinished
 * scalar: a prefix shown before the test can decide could fail it later, a value that looks right
 * and is not, so a tested match leaves only when its scalar completes.
 */
export declare type AzaJsonValueMatch = {
  readonly kind: "value-match";
  readonly test: AzaJsonValueTest;
  matches(text: string): boolean;
  toJSON(): {
    readonly value: AzaJsonValueTest;
  };
};
export declare type AzaJsonValueTest =
  | AzaJsonKeyTest
  | {
      readonly equals: string;
    };
export declare type AzaJsonViewFeature<Mode extends AzaJsonViewMode = AzaJsonViewMode> = {
  readonly feature: "view";
  readonly mode: Mode;
};
/**
 * Which view `snapshot()` builds: chosen once when the stream parser is made, like the report.
 * `shared` is read-only by contract: its open-container copy is unfrozen only for speed, and pulls
 * with no input between them return the same object, so a caller's change would show in the next
 * one. `owned` is a deep copy the caller may modify. `live` exposes changing read-only containers
 * through `current()`, never through a method promising a stable snapshot.
 */
export declare type AzaJsonViewMode = (typeof VIEW_MODES)[number];
export declare const COMPAT: Readonly<{
  readonly allowJavaScript: true;
  readonly recover: Readonly<{
    readonly "leading-zero-number": true;
    readonly "unquoted-root-string": true;
  }>;
}>;
/**
 * `confidence` for a set of repairs. 1.0 is untouched input; the documented reading is that below
 * 0.7 a caller should consider retrying the model and below 0.5 the output is likely garbled.
 *
 * The penalty table supplies the weights; the product is independent of event order.
 * Reports retain full penalty counts separately because this function scores only supplied entries.
 */
export declare const confidenceOf: (repairs: readonly AzaJsonRepair[]) => number;
declare type ConversionFailure = {
  readonly reason:
    | "number-syntax"
    | "wrong-type"
    | "unmapped-value"
    | "inexact-number"
    | "non-finite"
    | "empty-mean"
    | "invalid-range"
    | "out-of-range"
    | "json";
  readonly cause?: AzaJsonStreamFailure;
};
/**
 * Creates one caller-owned accounting scope. Metrics force diagnostics inside this scope so repair
 * counts come from the parser's own report instead of a second reader of the input. Invalid options
 * throw the `configurationError`, like every other constructor (HLD). The type omits `diagnostics`;
 * a JavaScript caller passing it is refused before resolution so metrics always receive a report.
 */
export declare function createMetrics<
  O extends Omit<AzaJsonParserOptions, "diagnostics"> = Record<never, never>,
>(options: Exact<O, Omit<AzaJsonParserOptions, "diagnostics">>): AzaJsonMetricsParser<O>;
export declare function createMetrics<
  O extends Omit<AzaJsonParserOptions, "diagnostics"> | undefined,
>(options: Exact<O, Omit<AzaJsonParserOptions, "diagnostics">>): AzaJsonMetricsParser<Given<O>>;
export declare function createMetrics<
  O extends Omit<AzaJsonParserOptions, "diagnostics"> = Record<never, never>,
>(): AzaJsonMetricsParser<O>;
export declare function createMetrics<O extends Omit<AzaJsonParserOptions, "diagnostics"> = never>(
  options?: Exact<NoInfer<O>, Omit<AzaJsonParserOptions, "diagnostics">>,
): AzaJsonMetricsParser<O>;
/**
 * Mints the mutable scan state for one stream, for the caller who has one stream and one
 * configuration. The state is one per stream, never shared.
 *
 * Invalid options throw a `TypeError` before any input is read (HLD); see `configurationError`.
 *
 * Many streams over the same configuration call `createStreamParser(parser, streamOptions)` instead,
 * which validates once. That is not a style preference: validating the parse options costs more
 * than minting the state, a visible share of a whole stream at LLM tool-call sizes, and
 * re-validating options that cannot have changed is the one thing the capability rule forbids
 * charging for.
 *
 * A separate controls argument preserves per-stream settings such as `view` without revalidating
 * the immutable parse configuration or retaining unrelated operations on the handle.
 */
export declare function createStreamParser<
  O extends AzaJsonParserOptions,
  S extends AzaJsonStreamOnlyOptions,
>(
  parser: AzaJsonParser<O>,
  options: Exact<S, AzaJsonStreamOnlyOptions>,
): AzaJsonStreamParser<O & S>;
export declare function createStreamParser<
  O extends AzaJsonParserOptions,
  S extends AzaJsonStreamOnlyOptions | undefined,
>(
  parser: AzaJsonParser<O>,
  options: Exact<S, AzaJsonStreamOnlyOptions>,
): AzaJsonStreamParser<O & Given<S>>;
export declare function createStreamParser<O extends AzaJsonParserOptions>(
  parser: AzaJsonParser<O>,
): AzaJsonStreamParser<O>;
export declare function createStreamParser<
  O extends AzaJsonParserOptions,
  S extends AzaJsonStreamOnlyOptions = never,
>(
  parser: AzaJsonParser<O>,
  options?: Exact<NoInfer<S>, AzaJsonStreamOnlyOptions>,
): AzaJsonStreamParser<O & S>;
export declare function createStreamParser<O extends AzaJsonStreamParserOptions>(
  options: Exact<O, AzaJsonStreamParserOptions>,
): AzaJsonStreamParser<O>;
export declare function createStreamParser<O extends AzaJsonStreamParserOptions | undefined>(
  options: Exact<O, AzaJsonStreamParserOptions>,
): AzaJsonStreamParser<Given<O>>;
export declare function createStreamParser<
  O extends AzaJsonStreamParserOptions = Record<never, never>,
>(): AzaJsonStreamParser<O>;
export declare function createStreamParser<O extends AzaJsonStreamParserOptions = never>(
  options?: Exact<NoInfer<O>, AzaJsonStreamParserOptions>,
): AzaJsonStreamParser<O>;
/** Deliver selected decoded scalar contents incrementally without retaining each complete string. */
export declare const decodedFragments: AzaJsonDecodedFragmentsFeature;
export declare const decodeUpdates: <
  Options extends AzaJsonTransferOptions | null | undefined = undefined,
>(
  source: AzaJsonChunkSource,
  options?: Exact<Options, AzaJsonTransferOptions>,
) => AzaJsonTransferStream<unknown>;
/**
 * The report feature: pass it as `{ diagnostics }`, or call it for other settings. Built by a pure
 * factory call so importing the package does no work for it and a bundler drops it when unused.
 */
export declare const diagnostics: AzaJsonDiagnosticsFeature;
/**
 * `snapshot()` exists when a view was configured or supplied by previews: a literal feature puts
 * it on the type, no feature leaves it out, and a value only known at run time makes it optional — the same rule as
 * the report, and for the same reason.
 */
declare type EffectiveView<V, P> = V extends null | undefined
  ? P extends AzaJsonPreviewFeature<infer View>
    ? View
    : undefined
  : V;
export declare const encodeUpdateBytes: <
  Options extends AzaJsonTransferOptions | null | undefined = undefined,
>(
  source: AsyncIterable<AzaJsonTransferInput> | Iterable<AzaJsonTransferInput>,
  onFailure: (failure: AzaJsonTransferFailure) => void | Promise<void>,
  options?: Exact<Options, AzaJsonTransferOptions>,
) => AsyncIterableIterator<Uint8Array>;
export declare const encodeUpdates: <
  Options extends AzaJsonTransferOptions | null | undefined = undefined,
>(
  source: AsyncIterable<AzaJsonTransferInput> | Iterable<AzaJsonTransferInput>,
  options?: Exact<Options, AzaJsonTransferOptions>,
) => AzaJsonTransferStream<Uint8Array>;
/**
 * `O` with every key the option type `A` lacks mapped to `never`, so a misspelt or foreign key is a
 * compile error naming that key. Needed because a generic parameter skips TypeScript's excess-property
 * check: the literal is inferred as `O`, and any `O` sharing one key with an all-optional type is
 * assignable to it, so `{ allowComent: true, maxDepth: 3 }` compiled. Runtime validation still
 * throws for the same key; this moves the report to where the caller is typing.
 */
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
/** Where the first candidate value sits in the source, for a caller who wants the text rather than the value. */
export declare function findJsonSpan<
  O extends AzaJsonParserOptions,
  C extends AzaJsonParserOptions | undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options: Exact<C, AzaJsonParserOptions>,
): AzaJsonSpanOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>;
export declare function findJsonSpan<
  O extends AzaJsonParserOptions,
  C extends AzaJsonParserOptions | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonParserOptions>,
): AzaJsonSpanOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>;
export declare function findJsonSpan(input: AzaJsonInput): AzaJsonSpanOutcome<Record<never, never>>;
export declare function findJsonSpan<O extends AzaJsonParserOptions | undefined>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonParserOptions>,
): AzaJsonSpanOutcome<Given<O>>;
/**
 * A single-value verb's success: `more: true` when the input holds a value after the returned one,
 * the one `parseMany` would deliver next (HLD P4), so a caller reading only the value can tell.
 */
declare type First<R> = R extends {
  readonly ok: true;
}
  ? R & {
      readonly more?: true;
    }
  : R;
declare type FragmentMode<Setting> = Setting extends undefined
  ? false
  : Setting extends AzaJsonDecodedFragmentsFeature
    ? true
    : Setting;
declare type FragmentResult<F, O extends AzaJsonStreamParserOptions> = F extends true
  ? AzaJsonResult<AzaJsonFragment, AzaJsonStreamFailure>
  : F extends AzaJsonSourceFragmentsFeature
    ? AzaJsonResult<AzaJsonSourceFragment, AzaJsonStreamFailure>
    : AzaJsonCompleted<
        AzaJsonResult<AzaJsonSelected<O, AzaJson, AzaJsonMatch>, AzaJsonStreamFailure>
      >;
/** Whether the stream's `select` delivers fragments; `boolean` when that is only known at run time. */
declare type FragmentsOf<O> = SelectionFragments<OptionOf<O, "select">>;
declare type FragmentView<O> = O extends {
  select: AzaJsonSelectFeature<true | AzaJsonSourceFragmentsFeature>;
  view: AzaJsonViewFeature;
}
  ? "view"
  : never;
/** Omitted options contribute no features; preserve each branch of a caller's settings union. */
declare type Given<O> = O extends undefined | null ? Record<never, never> : O;
/**
 * Matches the array elements from `from` up to, not including, `to`: the first ten rows, or
 * everything after a header row. An imported factory for the same reason as `keyMatch`: selecting
 * by exact key or index ships none of it (HLD D5).
 */
export declare const indexRange: (bounds: AzaJsonIndexBounds) => AzaJsonIndexRange;
/** Validate once and capture caller-owned options before any input is consumed. */
export declare function initParser<Options extends AzaJsonParserOptions>(
  options: Exact<Options, AzaJsonParserOptions>,
): AzaJsonParser<Options>;
export declare function initParser<Options extends AzaJsonParserOptions | undefined>(
  options: Exact<Options, AzaJsonParserOptions>,
): AzaJsonParser<Given<Options>>;
export declare function initParser<
  Options extends AzaJsonParserOptions = Record<never, never>,
>(): AzaJsonParser<Options>;
export declare function initParser<Options extends AzaJsonParserOptions = never>(
  options?: Exact<NoInfer<Options>, AzaJsonParserOptions>,
): AzaJsonParser<Options>;
/** Narrows to an exact number by the library's brand, never by field shape. */
export declare const isExactNumber: (value: unknown) => value is AzaJsonExactNumber;
export declare const json: AzaJsonNormalizationJson;
declare const jsonConversionBrand: unique symbol;
/** Matches an object member whose decoded key contains, starts with or ends with the text. */
export declare const keyMatch: (test: AzaJsonKeyTest) => AzaJsonKeyMatch;
export declare const LIVE_PREVIEW: Readonly<{
  view: typeof liveView;
  preview: AzaJsonPreviewFeature<typeof liveView>;
}>;
export declare const liveView: AzaJsonViewFeature<"live">;
/**
 * The default, and what `initParser()` with no arguments gives you. Everything a model reliably gets
 * wrong about JSON syntax is forgiven, `allowJavaScript` included, because the default gives the most
 * helpful recovery reasonably possible; healing is silent unless a report was asked for.
 *
 * `undefined`, `NaN` and `Infinity` really are different VALUES rather than misspellings, which is
 * the argument for asking first — but the alternative is worse. With them refused, recorded inputs
 * holding them fail outright, and BOTH verbs refuse them: `parse` returns a failure whose data the
 * caller must dig out of `recovered`, and `repair` returns `policy-refused`, which names the flag
 * rather than the obstacle. With them recognised, `parse` returns the real values and `repair`
 * writes each as `null`, keeping its key or array position and reporting it as `non-json-literal`.
 */
export declare const LLM_BALANCED: Readonly<{}>;
/**
 * Maximum recovery, for "parse whatever the model emitted". Dangerous keys are dropped rather than
 * kept. `allowJavaScript` is named although the default already sets it, for the reason `COMPAT`
 * gives: a preset promising a maximum must name what it needs, or it quietly loses it when a default
 * moves.
 */
export declare const LLM_FULL: Readonly<{
  readonly allowJavaScript: true;
  readonly onDangerousKey: "drop";
}>;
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
/**
 * The `locations` feature: pass it as `{ locations }` to add each value's source `span`. A value with
 * no code behind it, because span arithmetic is the position code every refusal already needs; it is
 * an import anyway so every optional feature has one spelling, and so `true` can be refused with a
 * message naming the import rather than accepted under one key and refused under the next.
 */
export declare const locations: AzaJsonLocationsFeature;
/**
 * A new summary of every input summary, inputs untouched: a caller summarising shards, files or a
 * stream it reads in pieces gets what one call over everything would give, counts, ranges,
 * completeness and damage included (repairs add up, `confidence` keeps the lowest). `maxPaths`
 * bounds the result as `shape` bounds a pass (default unbounded: the inputs were bounded already).
 * The walk itself is `foldShape`, which `shape` needs to commit each root; this export only names
 * the job, so its own import stays cheap.
 */
export declare const mergeShapes: (
  summaries: readonly AzaJsonShapeSummary[],
  options?: {
    readonly maxPaths?: number | null;
  } | null,
) => AzaJsonShapeSummary;
/**
 * The same check one level down, for the one nested option map: `recover` is inferred as part of
 * `O`, so a misspelt kind beside a valid one (`{ "trailing-coma": false, "single-quote": true }`)
 * escapes the weak-type check that catches a map of misspellings alone.
 */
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
export declare const NETWORK_PREVIEW: Readonly<{
  readonly view: AzaJsonViewFeature<"shared">;
  readonly preview: AzaJsonPreviewFeature<AzaJsonViewFeature<"shared">>;
  readonly pacing: AzaJsonStreamPacing;
}>;
export declare const normalize: (
  rule: AzaJsonNormalizationRule,
  reading: {
    readonly value: unknown;
    readonly cut?: AzaJsonCut | null | undefined;
    readonly open?: readonly AzaJsonSourcePath[] | null | undefined;
    readonly pending?: readonly AzaJsonNormalizationPending[] | null | undefined;
    readonly sourceCut?: AzaJsonCut | null | undefined;
    readonly present?: boolean | null | undefined;
  },
) => AzaJsonNormalized;
declare type OptionKeys<O> = O extends undefined | null ? never : keyof O;
/** An option's literal type, or `undefined` when the options type never mentions it. */
declare type OptionOf<O, K extends string> = O extends O
  ? K extends keyof O
    ? O[K]
    : undefined
  : never;
/**
 * Own override fields replace settings; optional fields can also leave the base value in place.
 * Distributes with `extends unknown` and tests overrides with `extends object`: `AzaJsonParserOptions` has
 * only optional keys, so TypeScript's weak-type rule fails `{ execution }` or `{ signal }` against
 * it, which turned a strategy-only parser's outcome into `never` and ignored a signal-only override.
 */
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
export declare const ownedView: AzaJsonViewFeature<"owned">;
/** The first value in the text, using the default settings. */
export declare function parse<
  O extends AzaJsonParserOptions,
  C extends AzaJsonParserOptions | undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options: Exact<C, AzaJsonParserOptions>,
): AzaJsonParseOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>;
export declare function parse<
  O extends AzaJsonParserOptions,
  C extends AzaJsonParserOptions | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonParserOptions>,
): AzaJsonParseOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>;
export declare function parse(input: AzaJsonInput): AzaJsonParseOutcome<Record<never, never>>;
export declare function parse<O extends AzaJsonParserOptions | undefined>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonParserOptions>,
): AzaJsonParseOutcome<Given<O>>;
/** Every value in the text, lazily. `[...parseMany(t)]` is the array. */
export declare function parseMany<
  O extends AzaJsonParserOptions,
  C extends AzaJsonParserOptions | undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options: Exact<C, AzaJsonParserOptions>,
): IterableIterator<AzaJsonManyOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export declare function parseMany<
  O extends AzaJsonParserOptions,
  C extends AzaJsonParserOptions | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonParserOptions>,
): IterableIterator<AzaJsonManyOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export declare function parseMany(
  input: AzaJsonInput,
): IterableIterator<AzaJsonManyOutcome<Record<never, never>>>;
export declare function parseMany<O extends AzaJsonParserOptions | undefined>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonParserOptions>,
): IterableIterator<AzaJsonManyOutcome<Given<O>>>;
/** Validated reusable configuration; imported verbs choose which operation code is reachable. */
declare class ParserConfiguration<Options extends AzaJsonParserOptions = AzaJsonParserOptions> {
  #private;
  private constructor();
  get options(): AzaJsonParserSettings;
  readonly close: (this: void) => AzaJsonResult<undefined, never>;
}
/**
 * Every value in a stream of chunks, as an item when it completes.
 *
 * The portable core, and deliberately the ONLY streaming entry point that also builds its parser.
 * It takes an async iterable rather than a platform stream type, so one function serves Node, Deno,
 * Bun, the browser and a hand-rolled generator with no `node:` import anywhere in the built graph —
 * asserted by `artifact:check` against `dist/`, never against source, since a source-level grep
 * would pass while the bundle carried `node:stream`. A caller whose downstream is a web stream
 * wraps it with `ReadableStream.from(parseStream(source))`: same values, same cancellation,
 * measured on node 24.20.0 and bun 1.4.0.
 *
 * Serving many streams on one configuration uses `parseStream(source, parser, streamOptions)`
 * instead, which is this same transport without re-validating options that cannot have changed.
 * This function is the one-shot form of exactly that call.
 *
 * Chunks may be text or bytes, mixed freely; a multi-byte character split across a chunk boundary
 * survives, because the decode is owned by the stream parser rather than done per chunk by a caller.
 *
 * Invalid options throw at the call, before the source is touched (HLD: the caller's bug, not an
 * ending). Every way the stream can end short of its input is the LAST item, typed: a
 * source of the wrong shape, a bound the scanner hit, a source that threw, an abort, a source that
 * finished and then refused to be released. A refused root is an ordinary failed item and the next
 * root still follows. Whatever the input left open is closed at the end, as one-shot `parse` does —
 * except after an abort, because then the input did not end. With `summary: true` the summary
 * follows the last item on every path.
 */
export declare function parseStream<O extends AzaJsonParserOptions, S extends StreamCallOptions>(
  source: AzaJsonChunkSource,
  parser: AzaJsonParser<O>,
  options: Exact<S, StreamCallOptions>,
): AzaJsonParsedStream<O & S>;
export declare function parseStream<
  O extends AzaJsonParserOptions,
  S extends StreamCallOptions | undefined,
>(
  source: AzaJsonChunkSource,
  parser: AzaJsonParser<O>,
  options: Exact<S, StreamCallOptions>,
): AzaJsonParsedStream<O & Given<S>>;
export declare function parseStream<O extends AzaJsonParserOptions>(
  source: AzaJsonChunkSource,
  parser: AzaJsonParser<O>,
): AzaJsonParsedStream<O>;
export declare function parseStream<
  O extends AzaJsonParserOptions,
  S extends StreamCallOptions = never,
>(
  source: AzaJsonChunkSource,
  parser: AzaJsonParser<O>,
  options?: Exact<NoInfer<S>, StreamCallOptions>,
): AzaJsonParsedStream<O & S>;
export declare function parseStream<O extends AzaJsonStreamOptions>(
  source: AzaJsonChunkSource,
  options: Exact<O, AzaJsonStreamOptions>,
): AzaJsonParsedStream<O>;
export declare function parseStream<O extends AzaJsonStreamOptions | undefined>(
  source: AzaJsonChunkSource,
  options: Exact<O, AzaJsonStreamOptions>,
): AzaJsonParsedStream<Given<O>>;
export declare function parseStream<O extends AzaJsonStreamOptions = Record<never, never>>(
  source: AzaJsonChunkSource,
): AzaJsonParsedStream<O>;
export declare function parseStream<O extends AzaJsonStreamOptions = never>(
  source: AzaJsonChunkSource,
  options?: Exact<NoInfer<O>, AzaJsonStreamOptions>,
): AzaJsonParsedStream<O>;
declare type Previewed<P, O extends AzaJsonStreamParserOptions> = P extends false | undefined
  ? never
  : AzaJsonStreamPreview<O>;
declare type PreviewKind<V> =
  V extends AzaJsonViewFeature<infer Mode> ? (Mode extends "live" ? "live" : "preview") : "preview";
export declare function project<
  O extends AzaJsonProjectOptions,
  C extends AzaJsonProjectOptions | undefined,
>(
  schema: AzaJsonSchema,
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options: Exact<C, AzaJsonProjectOptions>,
): AzaJsonProjected<AzaJsonParseOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export declare function project<
  O extends AzaJsonProjectOptions,
  C extends AzaJsonProjectOptions | undefined = undefined,
>(
  schema: AzaJsonSchema,
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonProjectOptions>,
): AzaJsonProjected<AzaJsonParseOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>>;
export declare function project(
  schema: AzaJsonSchema,
  input: AzaJsonInput,
): AzaJsonProjectOutcome<Record<never, never>>;
export declare function project<O extends AzaJsonProjectOptions | null | undefined>(
  schema: AzaJsonSchema,
  input: AzaJsonInput,
  options: Exact<O, AzaJsonProjectOptions>,
): AzaJsonProjectOutcome<Given<O>>;
/**
 * The partial state of a value, read against `schema`. Pass a stream snapshot or an outcome: its
 * `cut` says what is still being written, and no `cut` means the input finished the value. For
 * `anyOf`/`oneOf` an object lists the members of the first branch the current members can still fit;
 * the shown branch may change while the object is open. Numbers, booleans and null show only when
 * complete, so a partial never shows `12` that becomes `123`.
 */
export declare const projectPartial: (
  schema: AzaJsonSchema,
  of: {
    readonly value: AzaJson;
    readonly cut?: AzaJsonCut | null | undefined;
  },
  /** Keeps the schema's reading, so projecting every chunk reads it once; without it each call reads it. */
  parser?: AzaJsonParser | null,
) => AzaJsonPartialValue;
/** Public feature keys must not pull their scanner implementations into declaration output. */
declare type PublicFeatureValue = {
  diagnostics: AzaJsonDiagnosticsFeature;
  locations: AzaJsonLocationsFeature;
  safeText: AzaJsonSafeTextFeature;
  select: AzaJsonSelectFeature;
  skip: AzaJsonSkipFeature;
};
/** The repaired candidate as strict JSON text. An unchanged candidate comes back byte-identical. */
export declare function repair<
  O extends AzaJsonParserOptions,
  C extends AzaJsonParserOptions | undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options: Exact<C, AzaJsonParserOptions>,
): AzaJsonRepairOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>;
export declare function repair<
  O extends AzaJsonParserOptions,
  C extends AzaJsonParserOptions | undefined = undefined,
>(
  input: AzaJsonInput,
  parser: AzaJsonParser<O>,
  options?: Exact<NoInfer<C>, AzaJsonParserOptions>,
): AzaJsonRepairOutcome<Overridden<O, C>, AzaJsonParserClosedFailure>;
export declare function repair(input: AzaJsonInput): AzaJsonRepairOutcome<Record<never, never>>;
export declare function repair<O extends AzaJsonParserOptions | undefined>(
  input: AzaJsonInput,
  options: Exact<O, AzaJsonParserOptions>,
): AzaJsonRepairOutcome<Given<O>>;
/**
 * How much each repair costs `confidence`, as a fraction of remaining certainty.
 *
 * **Formatting repairs are free, and that is the whole design.** A trailing comma, a single quote or
 * a comment tells us the input was sloppy, not that anything was GUESSED — the value is exactly what
 * the author wrote. Only repairs that invented, dropped or reinterpreted data reduce confidence.
 *
 * Multiplicative, never additive: `∏(1 - penalty)`. That is what the package this came from does and
 * what its published thresholds were calibrated against, and it degrades smoothly — an additive sum
 * needs a clamp and hits zero after enough small repairs, which is a different promise to consumers.
 */
export declare const REPAIR_PENALTY: Readonly<Record<AzaJsonRepairKind, number>>;
declare type Report = {
  readonly counts: {
    readonly repairs: number;
    readonly errors: number;
  };
  readonly confidence: number;
};
/**
 * For text from an untrusted source: every decoded key and string loses the units that hide or forge
 * content (controls but tab and line breaks, bidirectional overrides and isolates, zero-width and
 * other invisible formatting), and a lone surrogate becomes U+FFFD, each change reported as
 * `unsafe-text` with its path. Opt-in, because the check costs a pass over input the built-in
 * parser otherwise reads without visiting each character.
 */
export declare const safeText: AzaJsonSafeTextFeature;
/** JSON Schema has no `undefined`: a recovered one is left out of `type` and out of `required`. */
declare type SchemaType = Exclude<AzaJsonShapeType, "undefined">;
/**
 * Selects parts of each value: every verb then returns matches rather than values. The paths are
 * validated and compiled HERE, once, so a malformed path throws where it was written and a value
 * passed to many calls is compiled once; the result is frozen and holds its own copy of the paths,
 * so a caller mutating their array afterwards changes nothing.
 */
export declare function select<const S extends AzaJsonSelectSettings = Record<never, never>>(
  paths: readonly AzaJsonSelectorPath[],
  settings?: S | AzaJsonSelectSettings,
  ...invalid: [S] extends [never]
    ? []
    : [Exclude<OptionKeys<S>, keyof AzaJsonSelectSettings>] extends [never]
      ? []
      : [never]
): AzaJsonSelectFeature<SelectionFragments_2<S>>;
declare type SelectionFragments<S> = S extends AzaJsonSelectFeature<infer F> ? F : false;
declare type SelectionFragments_2<S extends AzaJsonSelectSettings> = S extends AzaJsonSelectSettings
  ? "fragments" extends keyof S
    ? FragmentMode<S["fragments"]>
    : false
  : never;
/**
 * The shape of unknown JSON: the job an agent does today with `jq keys`, `type` and `length`, run
 * per level over a value built whole, answered in one call for damaged and streamed input too. It
 * folds each value `parseMany` delivers (a failure's recovered value included) and releases it, so
 * the answer can never disagree with what a parse returns (HLD: one root held at a time).
 */
export declare const shape: (
  input: AzaJsonInput,
  options?: AzaJsonShapeOptions | null,
) => AzaJsonShapeSummary;
/**
 * Job: summarise values that arrive over time (a log tailed in chunks, a reply streamed record by
 * record) without holding them: each added value folds into the trie and can be released. `shape`
 * is this accumulator fed by `parseMany`. Its own module, so a stream caller ships no whole-input
 * reader (HLD D5).
 *
 * `maxPaths` (default 256, about a screen) bounds the distinct paths kept; a value past it is
 * counted in `omitted`, never refused.
 */
export declare const shapeAccumulator: (
  options?: {
    readonly maxPaths?: number | null | undefined;
  } | null,
) => AzaJsonShapeAccumulator;
/** Walks with an explicit stack, never recursion, so a deep shape cannot exhaust the host stack. */
export declare const shapeToJsonSchema: (shape: AzaJsonShape) => AzaJsonShapeSchema;
export declare const sharedView: AzaJsonViewFeature<"shared">;
declare const SIMPLE_CONVERSIONS: readonly [
  "number",
  "string",
  "entries",
  "mean",
  "trim",
  "lowercase",
];
declare type SimpleConversion = (typeof SIMPLE_CONVERSIONS)[number];
/**
 * Object members not to build. A path must end in a key: an index or wildcard tail could remove an
 * array element and shift every later index, which is never done silently. Its own value rather
 * than a `select` setting, because skipping without selecting is a job of its own.
 */
export declare const skip: (paths: readonly AzaJsonSelectorPath[]) => AzaJsonSkipFeature;
/**
 * Orders keys by code point, which is the byte order of their UTF-8 text: what `serde_json`,
 * databases and the Rust package sort by. JavaScript's own string order compares UTF-16 units and
 * puts a character outside the basic plane (an emoji) before U+E000 to U+FFFF, so text sorted with
 * it would differ from the same value sorted anywhere else.
 */
export declare const sortedKeys: (left: string, right: string) => number;
/** Deliver selected scalar source text without constructing its complete recovered value. */
export declare const sourceFragments: AzaJsonSourceFragmentsFeature;
/** What `parseStream` on a parser takes per call: the stream-only options and a stop signal. */
declare type StreamCallOptions = AzaJsonStreamOnlyOptions & {
  signal?: AzaJsonStopSignal;
};
export declare const STREAMING_PREVIEW: Readonly<{
  readonly view: AzaJsonViewFeature<"shared">;
  readonly preview: AzaJsonPreviewFeature<AzaJsonViewFeature<"shared">>;
  readonly cutSuffix: true;
}>;
export declare const streamPacing: (
  requested?: AzaJsonStreamPacingOptions | null,
) => AzaJsonStreamPacing;
/** A fragment is a piece of a scalar, not a value, so only values and matches carry completion. */
declare type StreamResult<O extends AzaJsonStreamParserOptions> = FragmentResult<FragmentsOf<O>, O>;
/**
 * Every leniency off plus `maxErrors: 1`: the first forbidden construct ends the scan, so no second
 * recovery path exists to disagree with the ordinary one. This reports strict syntax; it is not a
 * replacement for `JSON.parse`, because the package still extracts the first value from prose. A
 * refusal inside prose that is then rejected leaves with the prose, so it neither fails nor stops.
 *
 * Named for what it guarantees, strict syntax, rather than for how fast it feels.
 */
export declare const STRICT: Readonly<{
  readonly allowComments: false;
  readonly allowSingleQuotes: false;
  readonly allowTrailingComma: false;
  readonly allowUnquotedKeys: false;
  readonly allowJavaScript: false;
  readonly repairBroken: false;
  readonly maxErrors: 1;
  readonly failFast: true;
}>;
export declare function stringify<O extends AzaJsonStringifyOptions | undefined>(
  value: unknown,
  options: Exact<O, AzaJsonStringifyOptions>,
): AzaJsonStringifyResult;
export declare function stringify<O extends AzaJsonStringifyOptions = never>(
  value: unknown,
  options?: Exact<NoInfer<O>, AzaJsonStringifyOptions>,
): AzaJsonStringifyResult;
declare type Summarised<S> = [S] extends [false | undefined] ? never : AzaJsonStreamSummary;
/** What the transport itself takes, as opposed to what shapes the parser behind it. */
declare type TransportOptions = {
  signal?: AzaJsonStopSignal | null;
};
/** Tries synchronous caller parsers in order and returns the first accepted value unchanged. */
export declare function tryParsers<
  const P extends readonly AzaJsonCustomParser[],
  Options extends AzaJsonTryParsersOptions<ReturnType<P[number]>> | undefined =
    AzaJsonTryParsersOptions<ReturnType<P[number]>>,
>(
  text: string,
  parsers: P,
  options: Exact<Options, AzaJsonTryParsersOptions<ReturnType<P[number]>>>,
): AzaJsonResult<Exclude<ReturnType<P[number]>, PromiseLike<unknown>>, AzaJsonTryParsersFailure>;
export declare function tryParsers<
  const P extends readonly AzaJsonCustomParser[],
  Options extends AzaJsonTryParsersOptions<ReturnType<P[number]>> = never,
>(
  text: string,
  parsers: P,
  options?: Exact<NoInfer<Options>, AzaJsonTryParsersOptions<ReturnType<P[number]>>>,
): AzaJsonResult<Exclude<ReturnType<P[number]>, PromiseLike<unknown>>, AzaJsonTryParsersFailure>;
export declare const unfrozenSharedView: AzaJsonViewFeature<"shared">;
/** Ends a path: the completed scalar whose text equals, contains, starts or ends with the text. */
export declare const valueMatch: (test: AzaJsonValueTest) => AzaJsonValueMatch;
declare const VIEW_MODES: readonly ["shared", "owned", "live"];
declare type Viewed<V, O extends AzaJsonStreamParserOptions> = [
  EffectiveView<V, OptionOf<O, "preview">>,
] extends [AzaJsonViewFeature<"live">]
  ? {
      current(): AzaJsonLiveReading<O>;
    }
  : [EffectiveView<V, OptionOf<O, "preview">>] extends [AzaJsonViewFeature<"shared" | "owned">]
    ? {
        snapshot(): AzaJsonSnapshotResult<O>;
      }
    : [EffectiveView<V, OptionOf<O, "preview">>] extends [undefined]
      ? Record<never, never>
      : {
          snapshot?(): AzaJsonSnapshotResult<O>;
          current?(): AzaJsonLiveReading<O>;
        };
declare type WorkerFailure = "failed" | "unsupported";
export {};
export type { AzaJsonExactNumber };
