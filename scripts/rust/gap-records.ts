// SPDX-License-Identifier: Apache-2.0
import { createReadStream } from "node:fs";
import { jsonLines } from "./json-lines";
import { createGunzip } from "node:zlib";
export const routes = ["typescript", "rust", "nativeRecovery"] as const;
export const verdicts = ["matched", "differs", "pending", "missing", "blocked"] as const;
export type Route = (typeof routes)[number];
export type Verdict = (typeof verdicts)[number];
export type Counts = Record<Route, Record<Verdict, number>>;
export type Entry = {
  kind: string;
  input?: object | string;
  route?: string;
  count?: number;
  partial?: number;
  workload?: string;
  source?: string;
  result?: unknown;
  requested?: object;
  bindingRoute?: string;
  nativeRoute?: string;
  actual?: unknown;
  expected?: unknown;
  scanner?: string;
  judgment?: string | Record<Route, Verdict>;
  events?: string[];
  text?: string;
  fixed?: string[];
  form?: string;
  calls?: Pick<Counts, "typescript" | "rust">;
  id?: string;
  setting?: string;
  control?: string;
  name?: string;
  side?: keyof typeof sides;
  surface?: string;
  job?: string | (string | number)[];
  file?: string;
  build?: string;
  p?: number;
  entry?: string;
  keys?: string[];
  requiredRepairs?: string[];
};
export type Delivery = Entry & {
  id: string;
  surface: string;
  judgment: Record<Route, Verdict>;
  typescript: string;
  rust?: string;
  nativeRecovery?: string | null;
  expected?: unknown;
  checked?: string;
};
export type Summary = {
  revision?: string;
  corpus: Counts;
  pending: Record<string, number>;
  complete: boolean;
  totals: Record<string, number>;
};

export async function* records(file: string) {
  const source = createReadStream(file);
  const input = file.endsWith(".gz") ? source.pipe(createGunzip()) : source;
  if (input !== source)
    source.on("error", (error) => {
      input.destroy(error);
    });
  for await (const line of jsonLines(input)) {
    const row = JSON.parse(line) as Entry;
    yield { row, line };
  }
}

export const sides = {
  TypeScript: "typescript",
  Rust: "rust",
  "Rust native recovery": "nativeRecovery",
} as const;

export function expand(delivery: Delivery) {
  const { judgment, typescript, rust: wire, nativeRecovery: direct, ...job } = delivery;
  const rust =
    judgment.rust === "missing" || judgment.rust === "blocked" ? null : (wire ?? typescript);
  const nativeRecovery =
    judgment.nativeRecovery === "missing" || judgment.nativeRecovery === "blocked"
      ? null
      : (direct ?? rust);
  const actual = { typescript, rust, nativeRecovery };
  const match = routes.find((route) => judgment[route] === "matched");
  // Only a full source comparison can lend its matching arm as the target.
  // Partial evidence lives on the input record and must stay partial.
  const expected = delivery.expected ?? (match === undefined ? null : actual[match]);
  return { ...job, judgment, expected, actual };
}
