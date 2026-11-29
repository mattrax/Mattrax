import { Context, Effect, FileSystem, Layer, Path } from "effect";
import { HttpClient } from "effect/http";
import { createHttpApi } from "./client.ts";
import type { MattraxApi } from "./client.ts";
import type { CliFailure } from "./settings.ts";
import {
  configPath,
  environmentValue,
  readStoredSettings,
  requireToken,
  resolveSettings,
} from "./settings.ts";
import type { ResolvedSettings, SettingsFlags } from "./settings.ts";

/**
 * The command-facing surface. Neither method declares FileSystem, Path or
 * HttpClient: those are satisfied by `processRuntimeLayer`, so a command that
 * only resolves settings does not leak infrastructure into its own signature.
 */
export interface CliRuntimeContract {
  readonly resolveSettings: (flags: SettingsFlags) => Effect.Effect<ResolvedSettings, CliFailure>;
  readonly api: (settings: ResolvedSettings) => Effect.Effect<MattraxApi, CliFailure>;
}

/**
 * Dependency boundary for commands: configuration resolution and API
 * construction. Tests replace this service with fixed settings and a fake API.
 */
export class CliRuntime extends Context.Service<CliRuntime, CliRuntimeContract>()(
  "@mattrax/cli/CliRuntime",
) {}

const apiCacheKey = (settings: ResolvedSettings, token: string): string =>
  `${settings.url}\u0000${token}`;

export const processRuntimeLayer = Layer.effect(
  CliRuntime,
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem;
    const paths = yield* Path.Path;
    const httpClient = yield* HttpClient.HttpClient;

    // One client per origin/token for the lifetime of the process. Commands
    // call `api` from their handler, not just once at startup, so without this
    // cache every call would rebuild the whole layer.
    const clients = new Map<string, MattraxApi>();

    const resolve: CliRuntimeContract["resolveSettings"] = (flags) =>
      Effect.gen(function* () {
        const path = yield* configPath;
        const stored = yield* readStoredSettings(path);
        const [url, token, tenant] = yield* Effect.all([
          environmentValue("MATTRAX_URL"),
          environmentValue("MATTRAX_TOKEN"),
          environmentValue("MATTRAX_TENANT"),
        ]);

        return yield* resolveSettings(flags, {
          env: { MATTRAX_URL: url, MATTRAX_TOKEN: token, MATTRAX_TENANT: tenant },
          stored,
          configPath: path,
        });
      }).pipe(
        Effect.provideService(FileSystem.FileSystem, fs),
        Effect.provideService(Path.Path, paths),
      );

    const api: CliRuntimeContract["api"] = (settings) =>
      requireToken(settings).pipe(
        Effect.map((token) => {
          const key = apiCacheKey(settings, token);
          const existing = clients.get(key);

          if (existing) return existing;

          const client = createHttpApi(httpClient, settings.url, token);

          clients.set(key, client);

          return client;
        }),
      );

    return CliRuntime.of({ resolveSettings: resolve, api });
  }),
);
