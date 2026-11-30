import type { IncomingMessage, ServerResponse } from "node:http";
import type { EdgeConfig } from "./config.js";
import { prepareEdgeRequest } from "./edge.js";
import { pathnameFromRequestTarget } from "./requestTarget.js";

export type RequestListenerOptions = {
  readonly origin: URL;
  readonly edge: EdgeConfig;
  readonly apiPath: (pathname: string) => boolean;
  readonly api: (request: IncomingMessage, response: ServerResponse) => void;
  readonly web: (request: IncomingMessage, response: ServerResponse) => void;
};

const reject = (
  request: IncomingMessage,
  response: ServerResponse,
  status: number,
  message: string,
): void => {
  const body = `${message}\n`;

  response.writeHead(status, {
    "content-type": "text/plain; charset=utf-8",
    "content-length": String(Buffer.byteLength(body)),
    "cache-control": "no-store",
    connection: "close",
  });
  // Drain any unread body so a rejected request cannot leave a stalled socket.
  request.resume();
  response.end(body);
};

/**
 * The real request listener, extracted from the process entry point so its
 * malformed-target and routing behaviour can be exercised without booting the
 * API bundle, migrations or cron scheduler.
 */
export const createRequestListener = ({
  origin,
  edge,
  apiPath,
  api,
  web,
}: RequestListenerOptions) => {
  return (request: IncomingMessage, response: ServerResponse): void => {
    const pathname = pathnameFromRequestTarget(request.url, origin);

    if (pathname === null) {
      reject(request, response, 400, "Bad Request");

      return;
    }

    // Edge mode authenticates the CloudFront distribution before any routing.
    // Health is exempt because Railway polls the container over its private
    // network. Everything else without the origin secret is rejected rather
    // than handed to the app with untrusted identity headers.
    if (!prepareEdgeRequest(edge, request.headers, request.method ?? "GET", pathname)) {
      reject(request, response, 403, "Forbidden");

      return;
    }

    if (!apiPath(pathname)) {
      web(request, response);

      return;
    }

    api(request, response);
  };
};

export const isApiPath = (pathname: string): boolean =>
  pathname === "/api" ||
  pathname.startsWith("/api/") ||
  pathname === "/mdm" ||
  pathname.startsWith("/mdm/") ||
  pathname === "/scim" ||
  pathname.startsWith("/scim/");
