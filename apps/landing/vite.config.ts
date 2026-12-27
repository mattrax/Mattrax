import { cloudflare } from "@cloudflare/vite-plugin";
import solid from "@solidjs/vite-plugin";
import tailwindcss from "@tailwindcss/vite";
import { prerender } from "prerender-crawler/vite";
import { spawn } from "node:child_process";
import { register } from "node:module";
import { createServer } from "node:net";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import type { Plugin } from "vite";

// Unit tests run in Node and inject their own bindings.
const isTest = process.env.VITEST !== undefined;

if (!isTest) register("./scripts/cloudflare-workers-hooks.mjs", import.meta.url);

const repoRoot = fileURLToPath(new URL("../..", import.meta.url));

/** Asks the OS for a free port; the listener closes before it is reused. */
function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const probe = createServer();
    probe.once("error", reject);
    probe.listen(0, "127.0.0.1", () => {
      const address = probe.address();
      probe.close(() =>
        typeof address === "object" && address ? resolve(address.port) : reject(new Error("no port")),
      );
    });
  });
}

/**
 * Runs the Rspress docs dev server alongside the landing dev server and
 * proxies /docs to it, so both preview together on one origin. It runs as a
 * child process so the Rspress CLI keeps its own restart on config changes.
 * The port is chosen per run because Rspress silently moves to another port
 * when its requested one is taken, which would break a fixed proxy target.
 */
function docsDevServer(): Plugin {
  let port: number;
  return {
    name: "mattrax:docs-dev-server",
    apply: "serve",
    async config() {
      port = await freePort();
      const docs = { target: `http://127.0.0.1:${port}`, changeOrigin: false, ws: true };
      return {
        server: {
          // Rsbuild's lazy compilation trigger lives at the root, not under the
          // docs base, so it is proxied too. Its HMR socket connects to the
          // docs server directly (see `builderConfig` in the Rspress config).
          proxy: { "/docs": docs, "/_rspack": docs },
        },
      };
    },
    configureServer(server) {
      const docs = spawn(
        "node_modules/.bin/rspress",
        ["dev", "-c", "docs/.config/rspress.config.ts", "--port", String(port)],
        { cwd: repoRoot, stdio: "inherit" },
      );
      const stop = () => docs.kill();
      process.once("exit", stop);
      server.httpServer?.once("close", () => {
        process.off("exit", stop);
        stop();
      });
    },
  };
}

export default defineConfig({
  plugins: [
    !isTest && cloudflare({ viteEnvironment: { name: "ssr" } }),
    !isTest && docsDevServer(),
    solid({ start: { middleware: "./src/middleware.ts" }, ssr: true }),
    tailwindcss(),
    prerender({
      mode: "static",
      // Write /legal/privacy as legal/privacy.html. Cloudflare serves that at
      // the slash-less URL the site links to; legal/privacy/index.html would
      // make every link and canonical URL a 307 to the trailing-slash form.
      autoSubfolderIndex: false,
      // /docs/* is the Rspress site, copied in after the build. Rendering the
      // nav's /docs link here would write the 404 page to docs.html, which
      // Cloudflare would then serve at /docs.
      // /services and /services/* pages are rendered on demand by the Worker.
      // /cal and /discord are redirects in public/_redirects.
      filter: (path) =>
        path !== "/docs" &&
        !path.startsWith("/docs/") &&
        path !== "/services" &&
        !path.startsWith("/services/") &&
        path !== "/cal" &&
        path !== "/discord" &&
        !/\.[a-z0-9]+$/i.test(path),
      // Cloudflare serves 404.html for any path without an asset. The
      // catch-all route renders the same page so hydration matches.
      pages: ["/", { path: "/404", filename: "404.html" }],
    }),
  ],
  resolve: {
    alias: {
      "~": fileURLToPath(new URL("./src", import.meta.url)),
    },
  },
  server: {
    port: 9060,
  },
  build: {
    target: "esnext",
    assetsInlineLimit: 0,
    // PERF_KIT=1 builds the sourcemaps and Rolldown report @rolldown/perf-kit reads.
    ...(process.env.PERF_KIT && {
      sourcemap: true,
      manifest: true,
      rolldownOptions: { devtools: { mode: "report" } },
    }),
  },
});
