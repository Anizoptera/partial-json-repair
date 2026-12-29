import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

/** Every directory a signal must remove, across all callers in this process (see removeOnSignal). */
const live = new Set<string>();
const SIGNALS = ["SIGINT", "SIGTERM"] as const;
const onSignal = (signal: NodeJS.Signals): void => {
  // Another listener means the process handles this signal itself (`check.ts` aborts its children and
  // reports what was stuck), so it does not die and its own `using`/`finally` removes the folders.
  // Exiting here would cut that graceful path short; this handler stands in only for default death.
  // An empty set means an earlier listener of this same signal already disposed every folder (the
  // runtime still calls a listener removed during the emit), so there is nothing left to stand in for.
  if (live.size === 0 || process.listenerCount(signal) > 1) return;
  for (const dir of live) rmSync(dir, { recursive: true, force: true });
  process.exit(signal === "SIGINT" ? 130 : 143);
};

/** A scratch directory that removes itself when its owner disposes it or a signal ends the process. */
export type Scratch = Disposable & { readonly path: string };

/**
 * A fresh directory `<parent>/<prefix>XXXXXX` for one job's intermediate files, removed on dispose
 * (`using scratch = scratchDir("pjr-x-")`), on an exception unwinding past that `using`, and on
 * SIGINT or SIGTERM, which skip `finally` and `using` alike. Every bench, probe, script and test makes
 * scratch through this one function, so none can register the folder for one ending and leak it on
 * another.
 *
 * `parent` defaults to the OS temp directory (RAM on the maintainer's machine). Pass a directory only
 * when the job needs the folder there: a cache entry written beside its final name and renamed into
 * place, or a bundle that must resolve the repository's `node_modules`.
 */
export function scratchDir(prefix: string, parent: string = tmpdir()): Scratch {
  const path = mkdtempSync(join(parent, prefix));
  const unregister = removeOnSignal(path);
  return {
    path,
    [Symbol.dispose]() {
      unregister();
      rmSync(path, { recursive: true, force: true });
      // A leftover is a leak the next run's `$TMPDIR` inherits; say so at the job that made it.
      if (existsSync(path)) throw new Error(`scratch remains after removal: ${path}`);
    },
  };
}

/**
 * Removes `dir` if SIGINT or SIGTERM ends the process before the caller's own `finally` runs.
 *
 * Why: a signal ends a Bun process without running `finally` (`scripts/AGENTS.md`, Scratch and
 * cleanup), and `check.ts` signals every child when the gate is stopped, so `mkdtemp` scratch
 * cleaned only in `finally` leaked into `$TMPDIR` on each stopped gate. The returned function
 * unregisters `dir`; call it in that same `finally`. Exit codes follow the shell convention
 * (128 + signal).
 *
 * ONE handler per signal serves every live directory in the process. A handler per directory each
 * ending with `process.exit` removed only the first registered directory before exiting and leaked
 * the rest, and stacked two listeners per directory past the runtime's listener-count warning when
 * `check.ts` ran its steps concurrently. The handlers are installed while any directory is live and
 * removed with the last, so a process holding no scratch keeps its default signal behaviour.
 */
function removeOnSignal(dir: string): () => void {
  if (live.size === 0) for (const signal of SIGNALS) process.on(signal, onSignal);
  live.add(dir);
  return () => {
    if (live.delete(dir) && live.size === 0)
      for (const signal of SIGNALS) process.off(signal, onSignal);
  };
}
