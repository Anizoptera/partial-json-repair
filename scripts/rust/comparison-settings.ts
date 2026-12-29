// SPDX-License-Identifier: Apache-2.0
import { DEFAULT_OPTIONS, OPTION_KINDS, resolveOptions } from "../../src/options";
import * as presets from "../../src/presets";
import { streamSettings } from "../../src/stream-settings";
import { encodeEngineConfiguration } from "../../rust/js-adapters/src/engine-configuration";
import {
  FIXED_BY_BINDING,
  RECOVER_BITS,
} from "../../rust/js-adapters/src/engine-options.generated";
import { corpusSettings, directStreamControls } from "../corpus/observe";

const fixed = new Set<string>(FIXED_BY_BINDING);

// Native-only fields must survive even when no corpus profile or wire frame mentions them.
export async function comparisonSettings() {
  const fields = await defaults();
  const stream = streamSettings(undefined);
  fields.base.set("summary", [stream.summary]);
  for (const key of ["preview", "view", "pacing"] as const)
    fields.base.set(key, [stream[key] ?? "unset"]);
  for (const key of ["select", "skip", "signal"])
    fields.base.set(key, ["unset", ...(fields.base.get(key)?.slice(1) ?? [])]);
  const required = new Set([
    ...Object.keys(OPTION_KINDS),
    ...corpusSettings,
    ...Object.keys(directStreamControls),
    // Resolved TypeScript state includes compiled internals. Only the Rust
    // constructor contributes additional names beyond the public profiles.
    ...Array.from(fields.base)
      .filter(([, values]) => values.length > 1)
      .map(([key]) => key),
    ...Object.keys(RECOVER_BITS).map((name) => "recover." + name),
  ]);
  required.delete("recover");
  return { ...fields, required };
}

async function defaults() {
  const resolved = new Map([
    ["Default", DEFAULT_OPTIONS] as const,
    ...Object.entries(presets).map(([k, v]) => [k, resolveOptions(v)] as const),
  ]);
  const frames = Array.from(resolved.values(), (options) => {
    const bytes = encodeEngineConfiguration(options);
    if ("unsupported" in bytes) throw new Error("Cannot encode preset field " + bytes.unsupported);
    const length = Buffer.alloc(2);
    length.writeUInt16LE(bytes.length);
    return Buffer.concat([length, bytes]);
  });
  const child = Bun.spawn(
    [
      process.execPath,
      "scripts/rust/cargo.ts",
      "run",
      "-q",
      "--manifest-path",
      "rust/Cargo.toml",
      "--locked",
      "--profile",
      "conform",
      "-p",
      "conformance",
      "--bin",
      "parser_defaults",
      "--",
      ...resolved.keys(),
    ],
    { stdin: Buffer.concat(frames), stderr: "inherit" },
  );
  const [code, text] = await Promise.all([child.exited, child.stdout.text()]);
  if (code !== 0 || !text.trim())
    throw new Error("Cannot read Rust defaults. Check parser_defaults above.");
  const tables = new Map<string, Map<string, unknown[]>>();
  let fields = new Map<string, unknown[]>();
  for (const line of text.trimEnd().split("\n")) {
    if (line.startsWith("[")) {
      const preset = line.slice(1, -1);
      const options = resolved.get(preset);
      if (!options) throw new Error("Unknown preset " + preset);
      fields = new Map();
      tables.set(preset, fields);
      for (const [k, v] of Object.entries(options))
        fields.set(k, [v === Infinity ? "unlimited" : v]);
      for (const [k, v] of Object.entries(options.recover)) fields.set("recover." + k, [v]);
      continue;
    }
    const [name, binding, native] = line.split("\t");
    if (name === undefined || name === "" || binding === undefined || native === undefined)
      throw new Error("Invalid defaults: " + line);
    const key =
      name.includes(".") || fixed.has(name)
        ? name
        : name.replaceAll(/_([a-z])/gu, (_, c: string) => c.toUpperCase());
    fields.set(key, [fields.get(key)?.[0], binding, native]);
  }
  const base = tables.get("Default");
  if (!base || tables.size !== resolved.size) throw new Error("Incomplete preset comparison");
  tables.delete("Default");
  return { base, tables };
}
