import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { readMigrations } from "./migrationsNode.js";

let root: string;

beforeAll(async () => {
  root = await mkdtemp(path.join(tmpdir(), "mattrax-migrations-"));
});

afterAll(async () => {
  await rm(root, { recursive: true, force: true });
});

describe("Node migration reader", () => {
  it("reads Drizzle folders in name order and ignores folders without SQL", async () => {
    await mkdir(path.join(root, "20261124010203_second"));
    await writeFile(
      path.join(root, "20261124010203_second", "migration.sql"),
      "CREATE TABLE b (id INT);\n--> statement-breakpoint\nINSERT INTO b VALUES (1);",
    );
    await mkdir(path.join(root, "20261124010201_first"));
    await writeFile(
      path.join(root, "20261124010201_first", "migration.sql"),
      "CREATE TABLE a (id INT);",
    );
    await mkdir(path.join(root, "20261124010204_no_sql"));

    const migrations = await readMigrations(root);

    expect(migrations).toHaveLength(2);
    expect(migrations.map((migration) => migration.name)).toEqual([
      "20261124010201_first",
      "20261124010203_second",
    ]);
    expect(migrations[0]).toMatchObject({
      statements: ["CREATE TABLE a (id INT);"],
      createdAt: Date.UTC(2026, 10, 24, 1, 2, 1),
    });
    expect(migrations[1]?.statements).toEqual([
      "CREATE TABLE b (id INT);",
      "INSERT INTO b VALUES (1);",
    ]);
    expect(migrations.every((migration) => /^[a-f0-9]{64}$/.test(migration.hash))).toBe(true);
  });
});
