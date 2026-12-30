import { Database } from "bun:sqlite";
import { existsSync, readFileSync, renameSync } from "node:fs";

/** Every row still readable from either end of a damaged file, which is then set aside. The counts are
 * a cache: a lost one is counted again, while a file that fails on some key stops a run midway. */
function salvaged(file: string): [string, string][] {
  if (!existsSync(file)) return [];
  const rows = new Map<string, string>();
  // Not read-only: that cannot finish what a stopped writer left in its journal.
  const db = new Database(file);
  db.run("PRAGMA busy_timeout = 5000");
  try {
    const sound = () => {
      try {
        const [first] = db.query<{ quick_check: string }, []>("PRAGMA quick_check(1)").all();
        return first?.quick_check === "ok";
      } catch (error) {
        const code = (error as { code?: string }).code ?? "";
        if (code.startsWith("SQLITE_CORRUPT") || code === "SQLITE_NOTADB") return false;
        throw error;
      }
    };
    if (sound()) return [];
    for (const order of ["ASC", "DESC"]) {
      try {
        const all = db.query<{ key: string; value: string }, []>(
          `SELECT key, value FROM observations ORDER BY key ${order}`,
        );
        for (const { key, value } of all.iterate()) {
          JSON.parse(value);
          rows.set(key, value);
        }
      } catch {
        // The first unreadable page ends this direction.
      }
    }
  } finally {
    db.close();
  }
  const aside = `${file}.corrupt`;
  renameSync(file, aside);
  console.error(
    `insn: the cache of counts was damaged. ${rows.size} counts carried over, the old file is ${aside}.`,
  );
  return [...rows];
}

// Each runner reads its own results first. Publishing a completed batch must
// neither rewrite unrelated builds nor erase a concurrent runner's progress.
export function observations<T extends object>(path: string, mode: "read" | "snapshot" | "live") {
  const file = path + ".sqlite";
  const readOnly = mode === "read";
  const kept = readOnly ? [] : salvaged(file);
  const db =
    readOnly && !existsSync(file)
      ? undefined
      : new Database(file, { readonly: readOnly, create: !readOnly });
  db?.run("PRAGMA busy_timeout = 5000");
  const initialized = () =>
    db
      ?.query<{ name: string }, []>("SELECT name FROM sqlite_master WHERE name='observations'")
      .get() != null;
  // Carry forward the expensive counts from the previous runner once. A reader
  // arriving during initialization can still use the intact JSON snapshot.
  const legacy = () =>
    existsSync(path + ".json")
      ? (JSON.parse(readFileSync(path + ".json", "utf8")) as T)
      : ({} as T);
  if (db && !readOnly && !initialized()) {
    db.transaction(() => {
      if (initialized()) return;
      db.run("CREATE TABLE observations (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID");
      const seed = db.query("INSERT INTO observations VALUES (?, ?)");
      if (kept.length > 0) for (const [key, value] of kept) seed.run(key, value);
      else
        for (const [key, value] of Object.entries(legacy())) seed.run(key, JSON.stringify(value));
    }).immediate();
  }
  const lookup =
    !readOnly || initialized()
      ? db?.query<{ value: string }, [string]>("SELECT value FROM observations WHERE key=?")
      : undefined;
  const local = lookup ? ({} as T) : legacy();
  const dirty = new Set<keyof T & string>();
  const save = readOnly
    ? undefined
    : db?.query("INSERT OR REPLACE INTO observations VALUES (?, ?)");
  const flush = db?.transaction(() => {
    for (const key of dirty) save?.run(key, JSON.stringify(local[key]));
  });
  const finish = () => {
    if (dirty.size === 0) return;
    flush?.immediate();
    dirty.clear();
  };
  return {
    get<K extends keyof T & string>(key: K): T[K] | undefined {
      // Pin each observed value for the rest of this report, including null.
      if (!Object.hasOwn(local, key)) {
        const row = lookup?.get(key);
        if (!row) return undefined;
        local[key] = JSON.parse(row.value) as T[K];
      }
      return local[key];
    },
    put<K extends keyof T & string>(key: K, value: T[K]) {
      if (!save) throw new Error("Read-only replay cannot publish observations");
      local[key] = value;
      dirty.add(key);
    },
    publish() {
      // A live build may mix two trees until the final fingerprint check.
      if (mode === "snapshot") finish();
    },
    finish,
    [Symbol.dispose]() {
      db?.close();
    },
  };
}
