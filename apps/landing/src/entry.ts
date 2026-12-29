/// <reference types="@solidjs/vite-plugin/virtual-modules" />
import solid from "virtual:solid-ssr-handler";
import { connect, isConnectRequest } from "~/services/server/server-connection";

export { ServerConnection } from "~/services/server/server-connection";

export default {
  fetch: (request, _env, ctx) => (isConnectRequest(request) ? connect(request, ctx.exports) : solid.fetch(request)),
  scheduled(_controller, _env, ctx) {
    ctx.waitUntil(import("~/services/edge/worker").then(({ runDailyCron }) => runDailyCron()));
  },
} satisfies ExportedHandler<Env>;
