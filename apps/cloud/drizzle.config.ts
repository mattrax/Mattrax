import { defineConfig } from "drizzle-kit";
import { credentialsFromUrl } from "./scripts/mysqlCredentials.ts";

const databaseUrl = process.env.DATABASE_URL?.trim();

const credentials = databaseUrl
  ? credentialsFromUrl(databaseUrl)
  : {
      host: process.env.DATABASE_HOST ?? "127.0.0.1",
      port: Number(process.env.DATABASE_PORT ?? 3306),
      user: process.env.DATABASE_USER ?? "mattrax",
      password: process.env.DATABASE_PASSWORD ?? "mattrax",
      database: process.env.DATABASE_NAME ?? "mattraxe",
    };

export default defineConfig({
  dialect: "mysql",
  schema: "../../packages/enterprise-core/src/schema.ts",
  out: "./migrations",
  dbCredentials: credentials,
});
