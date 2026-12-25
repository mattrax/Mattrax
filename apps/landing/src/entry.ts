/// <reference types="@solidjs/vite-plugin/virtual-modules" />
import solid from "virtual:solid-ssr-handler";
import { connect, isConnectRequest } from "~/services/server-connection";

export { ServerConnection } from "~/services/server-connection";

export default {
  fetch: (request, _env, ctx) => (isConnectRequest(request) ? connect(request, ctx.exports) : solid.fetch(request)),
  scheduled(_controller, _env, ctx) {
    ctx.waitUntil(import("~/services/worker").then(({ runDailyCron }) => runDailyCron()));
  },
} satisfies ExportedHandler<Env>;
