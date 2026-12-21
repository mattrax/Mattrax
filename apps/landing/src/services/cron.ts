/** The Worker's daily cron: vendor renewal, vendor key check, subscription re-sync and cleanup. */
import { Clock, Effect } from "effect";
import { resyncSubscriptions } from "./billing";
import { LinkStore } from "./link-store";
import { checkVendorKeyActivity } from "./alerts";
import { AccountStore, AuditStore } from "./store";
import { renewVendorCertificate } from "./vendor";

/**
 * Delete expired sessions, login codes the caps no longer count, old audit
 * events, pending links a day after they expired and expired re-key codes.
 */
export const deleteExpiredRows = Effect.fn("cron.deleteExpiredRows")(function* () {
  const accounts = yield* AccountStore;
  const audit = yield* AuditStore;
  const links = yield* LinkStore;
  const now = Math.floor((yield* Clock.currentTimeMillis) / 1000);
  yield* accounts.deleteExpired(now);
  yield* audit.deleteOld(now);
  yield* links.deleteExpired(now);
});

/** Each step runs even if an earlier one fails, so one failure cannot hide the others. */
export const dailyCron = Effect.fn("cron.daily")(function* () {
  const exits = [
    yield* Effect.exit(renewVendorCertificate()),
    yield* Effect.exit(checkVendorKeyActivity()),
    yield* Effect.exit(resyncSubscriptions()),
    yield* Effect.exit(deleteExpiredRows()),
  ];
  for (const exit of exits) {
    if (exit._tag === "Failure") yield* Effect.logError("A daily cron step failed", exit.cause);
  }
});