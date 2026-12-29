import { Effect } from "effect";

import { ServicesConfig } from "./platform";

export const isHosted = (keyId: string) => Effect.map(ServicesConfig, (config) => config.hostedServerKeys.includes(keyId));
