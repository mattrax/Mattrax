import solid from "@solidjs/vite-plugin";
import tailwindcss from "@tailwindcss/vite";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

const serverUrl = process.env.MATTRAX_SERVER_URL?.trim() || "http://127.0.0.1:9005";

export default defineConfig({
  experimental: {
    // Serve a bundled module graph in development instead of one request per module.
    bundledDev: true,
  },
  server: {
    port: 9050,
    proxy: {
      // The Vite dev server is the browser origin in development. API, OAuth and
      // protocol routes are served by `mattrax serve`, while the auth UI and HMR
      // stay on this origin.
      "/api": { target: serverUrl, changeOrigin: true },
      "/.well-known": { target: serverUrl, changeOrigin: true },
      "/oauth": { target: serverUrl, changeOrigin: true },
      "/auth": { target: serverUrl, changeOrigin: true },
      "/mdm": { target: serverUrl, changeOrigin: true },
      "/config.json": { target: serverUrl, changeOrigin: true },
      "/ph_4DkU": { target: serverUrl, changeOrigin: true },
      "^/enroll/[^/]+/context": { target: serverUrl, changeOrigin: true },
    },
  },
  plugins: [solid(), tailwindcss()],
  resolve: {
    alias: {
      "~": fileURLToPath(new URL("./src", import.meta.url)),
    },
  },
  build: {
    outDir: "dist",
    emptyOutDir: true,
  },
});
