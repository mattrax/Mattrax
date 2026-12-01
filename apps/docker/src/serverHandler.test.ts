import { createServer, request } from "node:http";
import type { IncomingMessage, ServerResponse } from "node:http";
import { createConnection } from "node:net";
import { afterEach, describe, expect, it } from "vitest";
import type { EdgeConfig } from "./config.js";
import { createRequestListener, isApiPath } from "./serverHandler.js";

const origin = new URL("https://mattrax.example.com");
const off: EdgeConfig = { mode: "off" };
const edge: EdgeConfig = {
  mode: "cloudfront",
  originSecret: "0123456789abcdef0123456789abcdef",
};

const servers: Array<ReturnType<typeof createServer>> = [];

afterEach(async () => {
  await Promise.all(
    servers.splice(0).map(
      (server) =>
        new Promise<void>((resolve) => {
          server.close(() => {
            resolve();
          });
          server.closeAllConnections();
        }),
    ),
  );
});

const serve = async (edgeConfig: EdgeConfig) => {
  const calls: string[] = [];
  const listener = createRequestListener({
    origin,
    edge: edgeConfig,
    apiPath: isApiPath,
    api: (_request: IncomingMessage, response: ServerResponse) => {
      calls.push("api");
      response.writeHead(200, { "content-type": "text/plain", "content-length": "3" });
      response.end("api");
    },
    web: (_request: IncomingMessage, response: ServerResponse) => {
      calls.push("web");
      response.writeHead(200, { "content-type": "text/plain", "content-length": "3" });
      response.end("web");
    },
  });
  const server = createServer(listener);
  servers.push(server);

  await new Promise<void>((resolve) => {
    server.listen(0, "127.0.0.1", () => {
      resolve();
    });
  });

  const address = server.address();

  if (address === null || typeof address === "string") throw new Error("server did not bind");

  return { port: address.port, calls };
};

const rawRequest = (port: number, head: string, body = "") =>
  new Promise<{ status: number; body: string }>((resolve, reject) => {
    const socket = createConnection({ host: "127.0.0.1", port });
    let data = "";

    socket.setEncoding("utf8");
    socket.on("data", (chunk: string) => {
      data += chunk;
    });
    socket.on("error", reject);
    socket.on("close", () => {
      const status = Number(/^HTTP\/1\.[01] (\d{3})/.exec(data)?.[1]);

      resolve({ status, body: data.slice(data.indexOf("\r\n\r\n") + 4) });
    });
    socket.write(head + body);
  });

const httpRequest = (port: number, path: string, method = "GET") =>
  new Promise<{ status: number | undefined; body: string }>((resolve, reject) => {
    const outgoing = request({ host: "127.0.0.1", port, path, method }, (response) => {
      let body = "";

      response.setEncoding("utf8");
      response.on("data", (chunk: string) => {
        body += chunk;
      });
      response.on("end", () => resolve({ status: response.statusCode, body }));
    });

    outgoing.on("error", reject);
    outgoing.end();
  });

describe("Node request listener", () => {
  it("returns 400 for GET // without invoking the web or API handler", async () => {
    const { port, calls } = await serve(off);
    const response = await rawRequest(
      port,
      "GET // HTTP/1.1\r\nHost: mattrax.example.com\r\nConnection: close\r\n\r\n",
    );

    expect(response.status).toBe(400);
    expect(response.body).toBe("Bad Request\n");
    expect(calls).toEqual([]);
  });

  it("routes origin-form API and dashboard paths", async () => {
    const { port, calls } = await serve(off);

    expect(await httpRequest(port, "/api/v1/me")).toEqual({ status: 200, body: "api" });
    expect(await httpRequest(port, "/login")).toEqual({ status: 200, body: "web" });
    expect(calls).toEqual(["api", "web"]);
  });

  it("exempts only GET/HEAD /api/health from the edge secret", async () => {
    const { port, calls } = await serve(edge);

    expect(await httpRequest(port, "/api/health")).toEqual({ status: 200, body: "api" });
    expect((await httpRequest(port, "/api/health", "HEAD")).status).toBe(200);

    expect((await httpRequest(port, "/health")).status).toBe(403);
    expect((await httpRequest(port, "/api/health", "POST")).status).toBe(403);
    expect((await httpRequest(port, "/api/v1/me")).status).toBe(403);

    expect(calls).toEqual(["api", "api"]);
  });
});
