import { Effect } from "effect";
import { checkVendorKeyActivity } from "../notify/alerts";
import { nowSeconds } from "../platform/common";
import { VendorStore } from "../platform/store";
import { TenantStore } from "../tenancy/tenant-store";
import { ROUTE_MAX_AGE_SECONDS } from "../tenancy/tenants";
import { renewVendorCertificate } from "../tenancy/vendor";

export const dailyCron = Effect.fn("cron.daily")(function* () {
  const now = yield* nowSeconds;
  yield* renewVendorCertificate().pipe(Effect.catch((error) => Effect.logError("Vendor certificate renewal failed", error)));
  yield* checkVendorKeyActivity().pipe(Effect.catch((error) => Effect.logError("Vendor key check failed", error)));
  const store = yield* TenantStore;
  yield* store.forgetBefore(now - ROUTE_MAX_AGE_SECONDS);
  const vendor = yield* VendorStore;
  yield* vendor.tokensDeleteExpired(now);
});
