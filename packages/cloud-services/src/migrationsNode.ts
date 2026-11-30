import { createHash } from "node:crypto";
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import type { Migration } from "./migrations.js";
import { folderMillis, hasErrnoCode } from "./migrations.js";

/**
 * Read Drizzle's migration folders from a Node filesystem.
 *
 * Kept on a separate subpath (`@mattrax/cloud-services/migrations-node`) because
 * the package root is bundled into the Cloudflare Worker and must not import
 * `node:crypto` or `node:fs`. Both self-host runners share this reader so their
 * bookkeeping cannot drift.
 */
export const readMigrations = async (directory: string): Promise<Migration[]> => {
  const entries = await readdir(directory, { withFileTypes: true });
  const migrations: Migration[] = [];

  for (const entry of entries) {
    if (!entry.isDirectory()) continue;

    const file = path.join(directory, entry.name, "migration.sql");

    try {
      const sql = await readFile(file, "utf8");
      migrations.push({
        name: entry.name,
        statements: sql
          .split("--> statement-breakpoint")
          .map((statement) => statement.trim())
          .filter(Boolean),
        hash: createHash("sha256").update(sql).digest("hex"),
        createdAt: folderMillis(entry.name),
      });
    } catch (error) {
      if (!hasErrnoCode(error, "ENOENT")) throw error;
    }
  }

  migrations.sort((left, right) => left.name.localeCompare(right.name));

  return migrations;
};
