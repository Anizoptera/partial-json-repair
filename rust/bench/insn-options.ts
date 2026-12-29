// SPDX-License-Identifier: Apache-2.0
export function observationMode(args: string[], pinned: boolean) {
  // A misspelled read-only option must never start a full measurement.
  const cached = args.find((arg) => arg === "--cached" || arg.startsWith("--cached="));
  const resume = args.find((arg) => arg.startsWith("--resume="));
  const readOnly = cached !== undefined;
  const revision =
    resume?.slice("--resume=".length) ??
    (cached === "--cached" ? undefined : cached?.slice("--cached=".length));
  const flags = [
    "--report",
    "--jobs",
    "--field",
    "--abs",
    "--check",
    "--coexist",
    "--extended",
    "--floors",
    "--kinds",
    "--lean",
    "--units",
  ];
  const badFlag = args.find(
    (arg) => arg.startsWith("-") && arg !== cached && arg !== resume && !flags.includes(arg),
  );
  if (
    args.includes("--report") &&
    (!readOnly || !pinned || revision === undefined || args.length !== 2)
  ) {
    console.error(
      "Use --report --cached=<commit> alone with pinned inputs. Reporting never measures.",
    );
    process.exit(2);
  }
  if (
    badFlag !== undefined ||
    revision === "" ||
    ((readOnly || resume !== undefined) && args.includes("--lean")) ||
    (resume !== undefined && (readOnly || !pinned || args.includes("--coexist")))
  ) {
    console.error(
      `insn: invalid option ${badFlag ?? resume ?? cached}. Use --cached[=<commit>] to read or --resume=<commit> <base> to fill gaps on pinned builds. Lean builds are uncached. See --help.`,
    );
    process.exit(2);
  }
  return { resume, readOnly, revision };
}
