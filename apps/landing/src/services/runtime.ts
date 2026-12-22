import type { Effect } from "effect";
import type { Entropy, Mailer, ServicesConfig, Vendor, VendorTrust, BurstLimit, KeyAudit } from "./platform";
import type { LinkStore } from "./link-store";
import type { Database, VendorStore } from "./store";
import type { StripeClient } from "./stripe";

export type AppServices =
  | Database
  | ServicesConfig
  | Entropy
  | StripeClient
  | Mailer
  | LinkStore
  | Vendor
  | VendorTrust
  | VendorStore
  | KeyAudit
  | BurstLimit;

export type AppEffect<A, E = never> = Effect.Effect<A, E, AppServices>;
