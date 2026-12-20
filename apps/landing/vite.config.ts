import { cloudflare } from "@cloudflare/vite-plugin";
import solid from "@solidjs/vite-plugin";
import tailwindcss from "@tailwindcss/vite";
import { prerender } from "prerender-crawler/vite";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [
    cloudflare({ viteEnvironment: { name: "ssr" } }),
    solid({ start: { middleware: "./src/middleware.ts" }, ssr: true }),
    tailwindcss(),
    prerender({ mode: "static" }),
  ],
  resolve: {
    alias: {
      "~": fileURLToPath(new URL("./src", import.meta.url)),
    },
  },
  server: {
    port: 9060,
    proxy: {
      "/ph_4DkU/static": {
        target: "https://us-assets.i.posthog.com",
        changeOrigin: true,
        rewrite: (path) => path.replace(/^\/ph_4DkU/, ""),
      },
      "/ph_4DkU/array": {
        target: "https://us-assets.i.posthog.com",
        changeOrigin: true,
        rewrite: (path) => path.replace(/^\/ph_4DkU/, ""),
      },
      "/ph_4DkU": {
        target: "https://us.i.posthog.com",
        changeOrigin: true,
        rewrite: (path) => path.replace(/^\/ph_4DkU/, ""),
      },
    },
  },
  build: {
    target: "esnext",
    assetsInlineLimit: 0,
  },
});
