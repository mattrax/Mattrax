import { DatabaseSync } from "node:sqlite";
import type { SQLInputValue } from "node:sqlite";
import type { D1Database } from "@cloudflare/workers-types";

/**
 * A small D1Database implementation over node:sqlite for tests.
 *
 * It preserves the parts the Worker relies on: `batch()` is atomic, statements
 * return `meta.changes`, and a constraint error rejects the whole batch. It is
 * intentionally not exported from the package root.
 */

type Params = ReadonlyArray<SQLInputValue>;

const meta = (changes: number) => ({
  changes,
  last_row_id: 0,
  rows_read: 0,
  rows_written: changes,
  duration: 0,
});

class MockStatement {
  constructor(
    private readonly database: DatabaseSync,
    private readonly sql: string,
    private readonly params: Params = [],
  ) {}

  bind(...params: Params) {
    return new MockStatement(this.database, this.sql, params);
  }

  private prepared() {
    return this.database.prepare(this.sql);
  }

  async all() {
    const rows = this.prepared().all(...this.params);

    return { results: rows, success: true, meta: meta(0) };
  }

  async first(column?: string) {
    const row = this.prepared().get(...this.params);

    if (row === undefined) return null;

    return column === undefined ? row : row[column];
  }

  async run() {
    const result = this.prepared().run(...this.params);

    return { results: [], success: true, meta: meta(Number(result.changes)) };
  }

  async raw() {
    return this.prepared()
      .all(...this.params)
      .map((row) => Object.values(row));
  }
}

export const makeMockD1 = () => {
  const database = new DatabaseSync(":memory:");

  const d1 = {
    prepare: (sql: string) => new MockStatement(database, sql),
    batch: async (statements: ReadonlyArray<MockStatement>) => {
      database.exec("BEGIN");

      try {
        const results = [];

        for (const statement of statements) results.push(await statement.run());

        database.exec("COMMIT");

        return results;
      } catch (error) {
        database.exec("ROLLBACK");

        throw error;
      }
    },
    exec: async (sql: string) => {
      database.exec(sql);

      return { count: 0, duration: 0 };
    },
    dump: async () => new ArrayBuffer(0),
    withSession: () => d1,
    close: () => database.close(),
  };

  return {
    // oxlint-disable-next-line quality/no-chained-type-assertions -- The mock implements the D1 surface used by D1Client; the cast is the test boundary.
    d1: d1 as unknown as D1Database,
    close: () => database.close(),
  };
};
