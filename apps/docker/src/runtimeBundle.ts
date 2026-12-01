import { Schema } from "effect";
import type { RuntimeExecutionContext } from "@mattrax/cloud-services";

/**
 * The shape the Node host needs from the staged API bundle.
 *
 * The bundle is imported at runtime from a path the compiler cannot see, so the
 * module namespace is untrusted: a stale or mis-staged artifact must fail at
 * startup, not on the first request or cron tick.
 */
export type RuntimeContext = RuntimeExecutionContext;

export type ScheduledController = {
  cron: string;
  scheduledTime: number;
  noRetry: () => void;
};

export type ApiRuntime = {
  fetch(request: Request, context: RuntimeContext): Promise<Response>;
  scheduled(controller: ScheduledController, context: RuntimeContext): Promise<void>;
  backgroundTasks?: {
    idle: () => Promise<void>;
    drain: (deadlineMs: number) => Promise<"drained" | "interrupted">;
  };
};

/** The shape the staged dashboard server exports. */
export type WebRuntime = {
  listener: (
    request: import("node:http").IncomingMessage,
    response: import("node:http").ServerResponse,
  ) => void;
};

const isApiRuntime = (value: unknown): value is ApiRuntime => {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;

  if (!("fetch" in value) || typeof value.fetch !== "function") return false;
  if (!("scheduled" in value) || typeof value.scheduled !== "function") return false;

  if (!("backgroundTasks" in value) || value.backgroundTasks === undefined) return true;

  const backgroundTasks = value.backgroundTasks;

  return (
    typeof backgroundTasks === "object" &&
    backgroundTasks !== null &&
    !Array.isArray(backgroundTasks) &&
    "idle" in backgroundTasks &&
    typeof backgroundTasks.idle === "function" &&
    "drain" in backgroundTasks &&
    typeof backgroundTasks.drain === "function"
  );
};

const isWebRuntime = (value: unknown): value is WebRuntime => {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;

  return "listener" in value && typeof value.listener === "function";
};

const ApiRuntimeSchema = Schema.declare(isApiRuntime);

const WebRuntimeSchema = Schema.declare(isWebRuntime);

/** Decode the dynamically imported API bundle before any request can reach it. */
export const decodeApiRuntime = (value: unknown): ApiRuntime =>
  Schema.decodeUnknownSync(ApiRuntimeSchema)(value);

/** Decode the dynamically imported dashboard bundle before accepting traffic. */
export const decodeWebRuntime = (value: unknown): WebRuntime =>
  Schema.decodeUnknownSync(WebRuntimeSchema)(value);
