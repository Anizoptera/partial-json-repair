import { Database } from "bun:sqlite";
import { existsSync, readFileSync } from "node:fs";

// Each runner reads its own results first. Publishing a completed batch must
// neither rewrite unrelated builds nor erase a concurrent runner's progress.
export function observations<T extends object>(path: string, mode: "read" | "snapshot" | "live") {
  const file = path + ".sqlite";
  const readOnly = mode === "read";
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
