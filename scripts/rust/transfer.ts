#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

import { isDeepStrictEqual } from "node:util";
import { spawnSync } from "node:child_process";
import { encodeUpdates, decodeUpdates } from "../../src/index";
import {
  TRANSFER_CASES,
  observeTransfer,
  recoverTransferCase,
  transferGraphReadings,
} from "../../test/transfer-cases";
import type { TransferObservation } from "../../test/transfer-cases";

// Version registration belongs to the test matrix, not the production codec. Every row runs
// both senders against both receivers; adding a version must not duplicate cases or assertions.
const protocols = [{ version: 2, encode: encodeUpdates, decode: decodeUpdates }] as const;
const languages = ["typescript", "rust"] as const;
const profiles = ["whole", "bytes", "varying"] as const;
const list = (value: unknown): value is readonly unknown[] => Array.isArray(value);

export const rustExecutables = (output: string): ReadonlyMap<string, string> => {
  const binaries = new Map<string, string>();
  for (const line of output.trim().split("\n")) {
    const row: unknown = JSON.parse(line);
    if (
      typeof row === "object" &&
      row !== null &&
      "reason" in row &&
      row.reason === "compiler-artifact" &&
      "executable" in row &&
      typeof row.executable === "string" &&
      "target" in row &&
      typeof row.target === "object" &&
      row.target !== null &&
      "name" in row.target &&
      typeof row.target.name === "string"
    )
      binaries.set(row.target.name, row.executable);
  }
  return binaries;
};

const build = (): string => {
  const result = spawnSync(
    "bun",
    [
      "scripts/rust/cargo.ts",
      "build",
      "--profile",
      "conform",
      "--manifest-path",
      "rust/Cargo.toml",
      "-p",
      "conformance",
      "--bin",
      "transfer",
      "--message-format=json",
    ],
    { encoding: "utf8" },
  );
  if (result.status !== 0)
    throw new Error(`transfer: Rust build failed\n${result.stderr}\n${result.stdout}`);
  const executable = rustExecutables(result.stdout).get("transfer");
  if (executable === undefined) throw new Error("transfer: Cargo returned no transfer executable");
  return executable;
};

const native = async (
  binary: string,
  requests: readonly unknown[],
): Promise<readonly unknown[]> => {
  const child = Bun.spawn([binary], {
    stdin: new Blob([requests.map((request) => JSON.stringify(request) + "\n").join("")]),
    stdout: "pipe",
    stderr: "pipe",
  });
  try {
    const [output, errors, status] = await Promise.all([
      new Response(child.stdout).text(),
      new Response(child.stderr).text(),
      child.exited,
    ]);
    if (status !== 0) throw new Error(`transfer: native codec failed\n${errors}`);
    const lines = output.trimEnd().split("\n");
    if (lines.length !== requests.length)
      throw new Error(
        `transfer: native codec returned ${lines.length} replies for ${requests.length} requests`,
      );
    return lines.map((line): unknown => JSON.parse(line));
  } finally {
    if (child.exitCode === null) {
      child.kill();
      await child.exited;
    }
  }
};

const chunksFor = (
  bytes: Uint8Array,
  profile: (typeof profiles)[number],
): readonly Uint8Array[] => {
  if (profile === "whole") return [bytes];
  const chunks: Uint8Array[] = [];
  let offset = 0;
  let width = 1;
  while (offset < bytes.length) {
    chunks.push(bytes.subarray(offset, offset + width));
    offset += width;
    if (profile === "varying") width = width < 64 ? width * 2 : 1;
  }
  return chunks;
};

interface Receipt {
  readonly name: string;
  readonly chunks: readonly Uint8Array[];
  readonly expected: readonly TransferObservation[];
  readonly stopAfter?: number;
  readonly sourceError?: string;
  readonly failure?: "invalid" | "source";
  readonly expectedPulls?: number;
}

const verify = (actual: unknown, job: Receipt): void => {
  if (
    !list(actual) ||
    actual.length !== 4 ||
    !isDeepStrictEqual(actual[0], job.expected) ||
    actual[3] !== true
  )
    throw new Error(
      `transfer: incorrect values or cleanup for ${job.name}\n${JSON.stringify(actual)}`,
    );
  const failure = actual[1];
  if (job.failure === undefined) {
    if (failure !== null)
      throw new Error(`transfer: unexpected failure for ${job.name}\n${JSON.stringify(failure)}`);
  } else if (
    !list(failure) ||
    failure[0] !== job.failure ||
    !isDeepStrictEqual(failure[1], job.expected.at(-1) ?? null) ||
    (job.failure === "source" && failure[2] !== job.sourceError)
  )
    throw new Error(
      `transfer: lost failure or recovery for ${job.name}\n${JSON.stringify(failure)}`,
    );
  if (typeof actual[2] !== "number" || !Number.isSafeInteger(actual[2]) || actual[2] < 1)
    throw new Error(`transfer: invalid pull count for ${job.name}`);
  if (job.expectedPulls !== undefined && actual[2] !== job.expectedPulls)
    throw new Error(`transfer: read beyond the terminal observation for ${job.name}`);
  if (job.stopAfter === 1) {
    let lines = 0;
    let expectedPulls = 0;
    for (const chunk of job.chunks) {
      expectedPulls++;
      for (const byte of chunk) if (byte === 10) lines++;
      if (lines >= 2) break;
    }
    if (actual[2] !== expectedPulls)
      throw new Error(`transfer: read ahead after consumer exit for ${job.name}`);
  }
};

const receive = async (job: Receipt, protocol: (typeof protocols)[number]): Promise<unknown> => {
  let pulls = 0;
  let released = false;
  const cause = job.sourceError === undefined ? undefined : new Error(job.sourceError);
  const source = new ReadableStream<Uint8Array>(
    {
      pull(controller) {
        const chunk = job.chunks[pulls++];
        if (chunk === undefined) {
          released = true;
          if (cause === undefined) controller.close();
          else controller.error(cause);
          return;
        }
        controller.enqueue(chunk);
      },
      cancel() {
        released = true;
      },
      // Consumer-exit checks measure requested reads, not a host queue filling ahead of demand.
    },
    { highWaterMark: 0 },
  );
  const received = protocol.decode(source);
  const readings: TransferObservation[] = [];
  let failure: unknown = null;
  const held: { readonly value: unknown; readonly expected: TransferObservation }[] = [];
  try {
    for await (const result of received) {
      if (!result.ok) {
        const last = result.failure.lastUpdate;
        failure =
          result.failure.kind === "source-failed"
            ? [
                "source",
                last === undefined ? null : observeTransfer(last.value),
                result.failure.cause === cause ? job.sourceError : "wrong cause",
              ]
            : ["invalid", last === undefined ? null : observeTransfer(last.value)];
        break;
      }
      const observed = observeTransfer(result.value);
      readings.push(observed);
      held.push({ value: result.value, expected: observed });
      if (readings.length === job.stopAfter) break;
    }
  } finally {
    await received.close();
  }
  for (const reading of held)
    if (!isDeepStrictEqual(observeTransfer(reading.value), reading.expected))
      throw new Error(`transfer: held reading changed for ${job.name}`);
  return [readings, failure, pulls, released];
};

const encodedWire = async (
  protocol: (typeof protocols)[number],
  values: readonly unknown[],
): Promise<string> => {
  const encoded = protocol.encode(values.map((value) => ({ ok: true as const, value })));
  let wire = "";
  const utf8 = new TextDecoder();
  try {
    for await (const packet of encoded) {
      if (!packet.ok) throw new Error(packet.failure.kind);
      wire += utf8.decode(packet.value, { stream: true });
    }
  } finally {
    await encoded.close();
  }
  return wire + utf8.decode();
};

export const checkTransfer = async (binary: string): Promise<void> => {
  const counts = await Promise.all(
    protocols.map(async (protocol) => {
      const values = TRANSFER_CASES.map((test) => recoverTransferCase(test));
      const expected = values.map((readings) => {
        const distinct: TransferObservation[] = [];
        for (const value of readings) {
          const observed = observeTransfer(value);
          if (!isDeepStrictEqual(distinct.at(-1), observed)) distinct.push(observed);
        }
        return distinct;
      });
      const nativeWires = await native(
        binary,
        TRANSFER_CASES.map((test) => ({
          readings: test.readings,
          nullPrototype: test.nullPrototype ?? false,
        })),
      );
      const typescriptWires = await Promise.all(
        values.map((value) => encodedWire(protocol, value)),
      );
      const jobs: Receipt[] = [];
      const graphValues = transferGraphReadings();
      const graphWire = new TextEncoder().encode(await encodedWire(protocol, graphValues));
      for (const profile of profiles)
        jobs.push({
          name: `typescript graph and sparse values ${profile}`,
          chunks: chunksFor(graphWire, profile),
          expected: graphValues.map((value) => observeTransfer(value)),
        });
      // Corrupt frames must not publish a partially applied value or consume later input.
      const initialFrame = '[0,[[0,[0],[["object",false,[["kept",1]]],["number","1"]]]]]\n';
      const wireHeader = `["partial-json-repair/${protocol.version}"]\n`;
      const initial = observeTransfer({ kept: 1 });
      const malformed = [
        "[2,[]]\n",
        "[0,[]]\n",
        "[1,[[99,[0]]]]\n",
        '[1,[[2,[8,"kept"]]]]\n',
        '[1,[[0,[0,"kept"],[["number","2"]]],[99,[0]]]]\n',
        '[1,[[0,[0],[["object",false,[["lost",7]]]]]]]\n',
        "prefix [1,[]]\n",
        "[1,[]\n",
      ];
      for (const [index, frame] of malformed.entries())
        for (const profile of profiles)
          jobs.push({
            name: `malformed ${index} ${profile}`,
            chunks: chunksFor(new TextEncoder().encode(wireHeader + initialFrame + frame), profile),
            expected: [initial],
            failure: "invalid",
          });
      jobs.push(
        {
          name: "unsupported version",
          chunks: [
            new TextEncoder().encode('["partial-json-repair/unsupported"]\n'),
            Uint8Array.of(91),
          ],
          expected: [],
          failure: "invalid",
          expectedPulls: 1,
        },
        {
          name: "empty update stream",
          chunks: [new TextEncoder().encode(wireHeader + "[0]\n")],
          expected: [],
          expectedPulls: 1,
        },
        { name: "missing header", chunks: [], expected: [], failure: "invalid", expectedPulls: 1 },
        {
          name: "invalid UTF-8",
          chunks: [new TextEncoder().encode(wireHeader + initialFrame), Uint8Array.of(255, 10)],
          expected: [initial],
          failure: "invalid",
          expectedPulls: 2,
        },
      );
      for (const sender of languages) {
        for (const [index, test] of TRANSFER_CASES.entries()) {
          const wire = sender === "typescript" ? typescriptWires[index] : nativeWires[index];
          if (typeof wire !== "string")
            throw new TypeError(`transfer: missing ${sender} wire for ${test.name}`);
          for (const retained of test.retainedText ?? [])
            if (wire.split(retained).length !== 2)
              throw new Error(`transfer: ${sender} retransmitted retained text for ${test.name}`);
          const bytes = new TextEncoder().encode(wire);
          const readings = expected[index];
          if (readings === undefined)
            throw new Error(`transfer: missing expected readings for ${test.name}`);
          const header: unknown = JSON.parse(wire.slice(0, wire.indexOf("\n")));
          if (!isDeepStrictEqual(header, [`partial-json-repair/${protocol.version}`]))
            throw new Error(`transfer: ${sender} emitted the wrong wire version`);
          for (const profile of profiles)
            jobs.push({
              name: `${sender} ${test.name} ${profile}`,
              chunks: chunksFor(bytes, profile),
              expected: readings,
            });
          jobs.push({
            name: `${sender} ${test.name} consumer exit`,
            chunks: chunksFor(bytes, "bytes"),
            expected: readings.slice(0, 1),
            stopAfter: 1,
          });
          const headerEnd = bytes.indexOf(10) + 1;
          const prefix = bytes.subarray(0, bytes.indexOf(10, headerEnd) + 1);
          const first = readings.slice(0, 1);
          jobs.push(
            {
              name: `${sender} ${test.name} interrupted frame`,
              chunks: [...chunksFor(prefix, "varying"), Uint8Array.of(91)],
              expected: first,
              failure: "invalid",
            },
            {
              name: `${sender} ${test.name} source failure`,
              chunks: chunksFor(prefix, "whole"),
              expected: first,
              failure: "source",
              sourceError: "original source failure",
            },
          );
        }
      }
      const rustReplies = await native(
        binary,
        jobs.map((job) => ({
          chunks: job.chunks.map((chunk) => Array.from(chunk)),
          hold: true,
          ...(job.stopAfter === undefined ? {} : { stopAfter: job.stopAfter }),
          ...(job.sourceError === undefined ? {} : { sourceError: job.sourceError }),
        })),
      );
      const receipts = await Promise.allSettled(jobs.map((job) => receive(job, protocol)));
      for (const [index, job] of jobs.entries()) {
        verify(rustReplies[index], { ...job, name: `${job.name} -> rust` });
        const receipt = receipts[index];
        if (receipt === undefined) throw new Error(`transfer: missing receipt for ${job.name}`);
        if (receipt.status === "rejected") throw receipt.reason;
        verify(receipt.value, { ...job, name: `${job.name} -> typescript` });
      }
      return jobs.length * languages.length;
    }),
  );
  const checked = counts.reduce((sum, count) => sum + count, 0);
  console.log(
    `transfer: ${checked} sender/receiver cases passed across ${protocols.length} wire version(s); all four language pairs`,
  );
};

if (import.meta.main) await checkTransfer(build());
