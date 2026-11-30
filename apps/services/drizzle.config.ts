import { defineConfig } from "drizzle-kit";

/**
 * The hosted services schema lives in Cloudflare D1 (SQLite).
 *
 * Generate a migration from `packages/enterprise-billing/src/schema.ts` with
 * `pnpm --filter @mattrax/services db:generate`, then apply it at deploy time
 * with `pnpm --filter @mattrax/services db:migrate` (the CI workflow runs the
 * same command before `cf deploy`). The Worker never runs migrations on boot.
 *
 * The pre-D1 MySQL migrations are kept under `migrations-mysql` for the
 * legacy Railway relay and the historical cutover only.
 */
export default defineConfig({
  dialect: "sqlite",
  schema: "../../packages/enterprise-billing/src/schema.ts",
  out: "./migrations",
});
