import { Effect } from "effect";
import { checkVendorKeyActivity } from "./alerts";
import { isHosted, pushLimit, reportUsage, resyncBilling } from "./billing";
import { nowSeconds } from "./common";
import { VendorStore } from "./store";
import { TenantStore } from "./tenant-store";
import { renewVendorCertificate } from "./vendor";

const pushLimits = Effect.gen(function* () {
  const store = yield* TenantStore;
  for (const server of yield* store.connectedServers()) {
    if (!(yield* isHosted(server.key_id))) continue;
    for (const tenant of yield* store.tenantsOf(server.key_id)) {
      if (!tenant.deleted) yield* pushLimit(server.key_id, tenant.tenant_id);
    }
  }
});

export const dailyCron = Effect.fn("cron.daily")(function* () {
  const now = yield* nowSeconds;
  yield* renewVendorCertificate().pipe(Effect.catch((error) => Effect.logError("Vendor certificate renewal failed", error)));
  yield* checkVendorKeyActivity().pipe(Effect.catch((error) => Effect.logError("Vendor key check failed", error)));
  yield* resyncBilling;
  yield* pushLimits;
  yield* reportUsage;
  const vendor = yield* VendorStore;
  yield* vendor.tokensDeleteExpired(now);
});
