import { Effect } from "effect";
import { checkVendorKeyActivity } from "./alerts";
import { reportUsage, resyncBilling } from "./billing";
import { nowSeconds } from "./common";
import { VendorStore } from "./store";
import { TenantStore } from "./tenant-store";
import { ROUTE_MAX_AGE_SECONDS } from "./tenants";
import { renewVendorCertificate } from "./vendor";

export const dailyCron = Effect.fn("cron.daily")(function* () {
  const now = yield* nowSeconds;
  yield* renewVendorCertificate().pipe(Effect.catch((error) => Effect.logError("Vendor certificate renewal failed", error)));
  yield* checkVendorKeyActivity().pipe(Effect.catch((error) => Effect.logError("Vendor key check failed", error)));
  const store = yield* TenantStore;
  yield* store.forgetSignInsBefore(now - ROUTE_MAX_AGE_SECONDS);
  yield* resyncBilling;
  yield* reportUsage;
  const vendor = yield* VendorStore;
  yield* vendor.tokensDeleteExpired(now);
});
