/// <reference types="@solidjs/vite-plugin/virtual-modules" />
/**
 * The Worker's entrypoint: Solid Start serves every request, and the daily
 * cron runs the hosted services' scheduled work.
 */
import solid from "virtual:solid-ssr-handler";

export default {
  fetch: (request) => solid.fetch(request),
  scheduled(_controller, _env, ctx) {
    ctx.waitUntil(
      import("~/services/worker")
        .then(({ runDailyCron }) => runDailyCron())
        .catch((error) => {
          console.error("Mattrax daily cron failed", error);
          throw error;
        }),
    );
  },
} satisfies ExportedHandler<Env>;