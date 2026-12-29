import type { Effect } from "effect";
import type { Connections } from "./connections";
import type { BurstLimit, Entropy, KeyAudit, Mailer, ServicesConfig, Vendor, VendorTrust } from "../platform/platform";
import type { Database, VendorStore } from "../platform/store";
import type { StripeClient } from "../platform/stripe";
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
  | BurstLimit;

export type AppEffect<A, E = never> = Effect.Effect<A, E, AppServices>;
