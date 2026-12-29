// SPDX-License-Identifier: Apache-2.0
import { parseStream, streamPacing, STREAMING_PREVIEW } from "../../src/index";

// Distinct digits expose skipped and repeated slices. Both readers receive
// the same two chunks, with enough data for progress inside the first one.
const body = Array.from({ length: 2048 }, (_, i) => String(i).padStart(4, "0")).join("");
const text = JSON.stringify({ ready: 1, body }) + " ";
// The long interval suppresses intermediate publications. Never sleep for it.
const requests = [0, 60_000, "off", "stop", "long", "short"] as const;
type Request = (typeof requests)[number];

async function observe(request: Request) {
  const stop = new AbortController();
  let pulls = 0;
  let released = false;
  function* source() {
    try {
      for (const chunk of [text, " "]) {
        pulls++;
        yield chunk;
      }
    } finally {
      released = true;
    }
  }
  const budget = request === "short" || request === "long";
  const stream = parseStream(source(), {
    ...STREAMING_PREVIEW,
    preview: request === "off" ? false : STREAMING_PREVIEW.preview,
    signal: stop.signal,
    pacing: streamPacing({
      publicationMilliseconds: budget || request === 60_000 ? 60_000 : 0,
      workMilliseconds: budget ? (request === "short" ? 0.001 : 60_000) : null,
    }),
  });
  let turns = 0;
  let pending: ReturnType<typeof setImmediate> | undefined;
  function tick() {
    turns++;
    pending = setImmediate(tick);
  }
  const events: string[] = [];
  try {
    for await (const item of stream) {
      if ("outcome" in item) {
        events.push(item.outcome.ok ? "preview " + JSON.stringify(item.outcome.value) : "refused");
        if (request === "stop") stop.abort();
        if (budget && pending === undefined) pending = setImmediate(tick);
      } else if (item.ok && item.complete) events.push("final " + JSON.stringify(item.value));
      else if (!item.ok && item.failure.kind === "aborted")
        events.push("aborted " + JSON.stringify(item.failure.recovered?.value));
      else events.push("unexpected " + JSON.stringify(item));
    }
  } finally {
    if (pending !== undefined) clearImmediate(pending);
    await stream.close();
  }
  if (!released) events.push("source still held");
  return { events, pulls, turns };
}

// Validate against the generator, not the other package. Retain the raw
// events so missing content can be inspected without repeating the call.
function prefixes(events: string[]) {
  let previous = 0;
  for (const event of events) {
    if (!event.startsWith("preview ")) return false;
    const reading: unknown = JSON.parse(event.slice(8));
    if (
      reading === null ||
      typeof reading !== "object" ||
      !("body" in reading) ||
      typeof reading.body !== "string"
    )
      return false;
    const size = reading.body.length - 1;
    if (
      size <= previous ||
      size >= body.length ||
      event !== "preview " + JSON.stringify({ ready: 1, body: body.slice(0, size) + "…" })
    )
      return false;
    previous = size;
  }
  return previous > 0;
}

export async function streamControls(
  binary: string,
  emit: (kind: string, entry: object) => void,
  tally: (setting: string, side: "rust" | "typescript", result: "matched" | "differs") => void,
) {
  const child = Bun.spawn([binary], {
    stdin: Buffer.from([text, ...requests, ""].join("\n")),
    stderr: "inherit",
  });
  const [raw, status, calls] = await Promise.all([
    new Response(child.stdout).text(),
    child.exited,
    // Concurrent streams share the smallest active budget. Overlap would
    // make an ignored work setting indistinguishable from cooperation.
    Array.fromAsync(requests, observe),
  ]);
  if (status !== 0) throw new Error("Native stream observation failed");
  const lines = raw.trimEnd().split("\n");
  // The iterator owns the live parser. Dropping it stops pulls but
  // cannot return its state. A separate stop tests the boundary API only.
  emit("capability gap", {
    name: "signal",
    rust: "preview iterator has no retained cancellation",
    available: "iterator drop and separate boundary stop",
  });
  emit("stream input", {
    text,
    tail: " ",
    expected: { ready: 1, body },
    unit: "publication milliseconds",
    stop: "after first preview",
    typescript: "parseStream, STREAMING_PREVIEW, signal.abort",
    rust: "parse_stream drop, separate boundary view + stop at that prefix, parse_stream_async work",
    workMilliseconds: {
      short: 0.001,
      long: { typescript: 60_000, rust: 4294967.295 },
      publication: 60_000,
    },
  });
  let cursor = 0;
  const revisions = new Map<string, number>();
  const baseline = new Map<string, number>();
  for (const [i, request] of requests.entries()) {
    let end = cursor;
    while (end < lines.length && lines[end]?.startsWith("pulls ") !== true) end++;
    if (end === lines.length) throw new Error("Missing native stream result for " + request);
    const work = request === "short" || request === "long";
    const rust = {
      events: lines.slice(cursor, work ? end - 1 : end),
      pulls: Number(lines[end]?.slice(6)),
      turns: work ? Number(lines[end - 1]?.split(" ")[1]) : 0,
    };
    cursor = end + 1;
    const typescript = calls[i];
    if (!typescript) throw new Error("Missing TypeScript stream result for " + request);
    for (const side of ["rust", "typescript"] as const) {
      const { events, pulls, turns } = side === "rust" ? rust : typescript;
      const stopped = request === "stop";
      const previews = stopped ? events.slice(0, 1) : events.slice(0, -1);
      const prefix = events[0]?.slice(8);
      const terminal = stopped
        ? events.at(-1) === "aborted " + prefix &&
          (side === "rust"
            ? events.length === 3 && events[1] === "view " + prefix
            : events.length === 2)
        : events.at(-1) === "final " + text.trimEnd();
      if (request === 0) revisions.set(side, previews.length);
      if (request === "long") baseline.set(side, turns);
      const valid =
        (request === "off" ? previews.length === 0 : prefixes(previews)) &&
        (request !== "short" || turns > (baseline.get(side) ?? Infinity)) &&
        terminal &&
        pulls === (stopped ? 1 : 2) &&
        (request !== 60_000 || previews.length < (revisions.get(side) ?? 0));
      const setting = stopped
        ? "signal"
        : request === "off" || request === 0
          ? "preview"
          : "pacing";
      tally(setting, side, valid ? "matched" : "differs");
      emit(valid ? "stream observation" : "stream mismatch", {
        setting,
        turns,
        side,
        request,
        events,
        pulls,
        revisions: previews.length,
      });
    }
  }
  if (cursor !== lines.length) throw new Error("Unexpected native stream results");
}
