import type { Effect } from "effect";
import type { Connections } from "./connections";
import type { BurstLimit, CloudKeys, Entropy, KeyAudit, Mailer, ServicesConfig, Vendor, VendorTrust } from "./platform";
import type { Database, VendorStore } from "./store";
import type { StripeClient } from "./stripe";
import type { TenantStore } from "./tenant-store";

export type AppServices =
  | Database
  | ServicesConfig
  | Entropy
  | StripeClient
  | Mailer
  | TenantStore
  | Connections
  | Vendor
  | VendorTrust
  | VendorStore
  | KeyAudit
  | BurstLimit
  | CloudKeys;

export type AppEffect<A, E = never> = Effect.Effect<A, E, AppServices>;
