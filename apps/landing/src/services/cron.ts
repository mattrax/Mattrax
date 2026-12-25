import { Effect } from "effect";
import { checkVendorKeyActivity } from "./alerts";
import { reportUsage, resyncBilling } from "./billing";
import { nowSeconds } from "./common";
import { VendorStore } from "./store";
import { renewVendorCertificate } from "./vendor";

export const dailyCron = Effect.fn("cron.daily")(function* () {
  const now = yield* nowSeconds;
  yield* renewVendorCertificate().pipe(Effect.catch((error) => Effect.logError("Vendor certificate renewal failed", error)));
  yield* checkVendorKeyActivity().pipe(Effect.catch((error) => Effect.logError("Vendor key check failed", error)));
  yield* resyncBilling;
  yield* reportUsage;
  const vendor = yield* VendorStore;
  yield* vendor.tokensDeleteExpired(now);
});
