import { builtinModules } from "node:module";
import { defineConfig } from "vite";

/**
 * Node build of the container host.
 *
 * The API has its own bundle (`vite.config.ts`). This entry bundles the small
 * amount of host code around it — configuration, migrations, the CloudFront
 * boundary, the cron scheduler and its advisory lock. Bundling is deliberate:
 * the runtime stage runs plain JavaScript without a TypeScript loader, and
 * Node refuses to strip types for workspace packages under `node_modules`.
 * The API and dashboard bundles are still imported by absolute path at boot.
 */

const builtins = new Set(builtinModules.flatMap((name) => [name, `node:${name}`]));

export default defineConfig({
  ssr: {
    target: "node",
    noExternal: true,
  },
  build: {
    ssr: "src/server.ts",
    outDir: "dist/server",
    emptyOutDir: true,
    target: "node24",
    minify: true,
    rolldownOptions: {
      external: (id: string) => builtins.has(id) || id.startsWith("node:"),
    },
  },
});
