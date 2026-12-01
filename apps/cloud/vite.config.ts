import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import { cloudflare } from "@cloudflare/vite-plugin";

/** Local compact stand-ins for large generated dependency tables. */
const awsSslProfilesStub = fileURLToPath(new URL("./aws-ssl-profiles.stub.ts", import.meta.url));

const tldtsStub = fileURLToPath(new URL("./tldts.stub.ts", import.meta.url));

const iconvStub = fileURLToPath(new URL("./iconv-lite.stub.ts", import.meta.url));

/** The release tag is passed by release.yml; a source build is the package version. */
const packageJson: unknown = JSON.parse(
  readFileSync(fileURLToPath(new URL("./package.json", import.meta.url)), "utf8"),
);

const packageVersion =
  typeof packageJson === "object" &&
  packageJson !== null &&
  "version" in packageJson &&
  typeof packageJson.version === "string"
    ? packageJson.version
    : "0.0.0";

const serverVersion = process.env.MATTRAX_VERSION?.trim().replace(/^v/i, "") || packageVersion;

export default defineConfig({
  // Rolldown's build report feeds @rolldown/perf-kit, which is how the API
  // Worker's startup closure is measured:
  //
  //   pnpm --filter @mattrax/cloud perf:report
  //   pnpm exec perf-kit graph --report node_modules/.rolldown/report/.cloudflare/output/v1/workers/mattrax-api/bundle
  //
  // Opt-in: a normal production build must not emit sourcemaps.
  ...(process.env.MATTRAX_PERF_REPORT === "1"
    ? {
        build: {
          sourcemap: true,
          rolldownOptions: { devtools: { mode: "report" as const } },
        },
      }
    : {}),
  // Bake the release version into `serverVersion()` for hosts whose runtime
  // environment is not exposed to the bundle. A Node container also passes
  // `MATTRAX_VERSION` at runtime, which wins.
  define: {
    __MATTRAX_VERSION__: JSON.stringify(serverVersion),
  },
  resolve: {
    alias: {
      "aws-ssl-profiles": awsSslProfilesStub,
      tldts: tldtsStub,
      "iconv-lite": iconvStub,
    },
  },
  server: {
    port: 9050,
    allowedHosts: ["dev.otbeaumont.me"],
  },
  plugins: [cloudflare()],
});
