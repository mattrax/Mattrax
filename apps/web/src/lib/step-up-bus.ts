import { createSignal } from "solid-js";
import { Deferred, Effect } from "effect";
import {
  STEP_UP_METHODS,
  StepUpActionSchema,
  StepUpMethodSchema,
} from "@mattrax/enterprise-domain/client";
import type { StepUpAction, StepUpMethod } from "@mattrax/enterprise-domain/client";

/**
 * The action catalogue and its schemas come from the domain contract so a
 * server action that gains a step-up requirement cannot go unlabelled here.
 */
export { STEP_UP_METHODS, StepUpActionSchema, StepUpMethodSchema };
export type { StepUpAction, StepUpMethod };

export type StepUpRequest = {
  readonly action: StepUpAction;
  readonly methods: ReadonlyArray<StepUpMethod>;
};

/**
 * Grants are short-lived and bound to one action. Keeping them in memory (never
 * in localStorage) means closing the tab discards them.
 */
const grants = new Map<StepUpAction, { grant: string; expiresAtMillis: number }>();

export const stepUpGrant = (action: StepUpAction | undefined) => {
  if (!action) return undefined;
  const current = grants.get(action);

  if (!current) return undefined;

  if (current.expiresAtMillis <= Date.now() + 5_000) {
    grants.delete(action);

    return undefined;
  }

  return current.grant;
};

export const rememberStepUpGrant = (
  action: StepUpAction,
  grant: string,
  expiresAtMillis: number,
) => {
  grants.set(action, { grant, expiresAtMillis });
};

export const forgetStepUpGrants = () => grants.clear();

const [pending, setPending] = createSignal<StepUpRequest | null>(null);

let pendingAction: StepUpAction | null = null;

type Waiter = {
  readonly deferred: Deferred.Deferred<string, Error>;
};

let waiters: Waiter[] = [];

export const pendingStepUp = pending;

/**
 * Drop a waiter that will never observe the result.
 *
 * A dialog whose last waiter was interrupted has nobody to notify, so it is
 * dismissed rather than left on screen with callbacks that settle a Deferred
 * nobody awaits. Other waiters of the same action keep the dialog open.
 */
const deregister = (waiter: Waiter): void => {
  waiters = waiters.filter((candidate) => candidate !== waiter);

  if (waiters.length === 0 && pendingAction !== null) {
    pendingAction = null;
    setPending(null);
  }
};

const awaitGrant = (waiter: Waiter): Effect.Effect<string, Error> =>
  Deferred.await(waiter.deferred).pipe(
    // An interrupted caller must not stay in the waiter list; the finalizer
    // also closes the dialog if it was the only remaining request.
    Effect.onInterrupt(() => Effect.sync(() => deregister(waiter))),
  );

const settle = (grant: string): void => {
  const current = pending();

  if (!current) return;
  const pendingWaiters = waiters;
  waiters = [];
  pendingAction = null;
  setPending(null);

  for (const waiter of pendingWaiters) Deferred.doneUnsafe(waiter.deferred, Effect.succeed(grant));
};

const failWaiters = (error: Error): void => {
  const current = pending();

  if (!current) return;
  const pendingWaiters = waiters;
  waiters = [];
  pendingAction = null;
  setPending(null);

  for (const waiter of pendingWaiters) Deferred.doneUnsafe(waiter.deferred, Effect.fail(error));
};

/**
 * Ask the UI to collect a step-up. Resolves with a grant once the user
 * completes a factor; rejects when they cancel. Concurrent requests for the
 * same action share one dialog and all resolve with the resulting grant, so a
 * bulk device action cannot hang on a single waiter slot.
 *
 * Each caller owns a `Deferred`; the prompt settles all of them. Interrupting
 * the returned effect (or its host scope) removes that waiter, so an abandoned
 * bulk action cannot be resolved into a closed dialog.
 */
export const requestStepUpEffect = (
  action: StepUpAction,
  methods: ReadonlyArray<StepUpMethod> = ["passkey", "totp"],
): Effect.Effect<string, Error> =>
  Effect.suspend(() => {
    const existing = stepUpGrant(action);

    if (existing) return Effect.succeed(existing);

    const waiter: Waiter = { deferred: Deferred.makeUnsafe<string, Error>() };

    if (pendingAction === action) {
      waiters.push(waiter);

      return awaitGrant(waiter);
    }

    if (pendingAction !== null)
      return Effect.fail(new Error("Another confirmation is already open"));

    pendingAction = action;
    waiters = [waiter];
    setPending({ action, methods });

    return awaitGrant(waiter);
  });

/**
 * Promise adapter used by the client flows.
 *
 * The dialog's close/cancel path rejects every waiter, so a component that
 * unmounts the prompt also settles the callers. A host that owns a scope or
 * `AbortSignal` should run `requestStepUpEffect` instead and pass it to
 * `Effect.runPromise`, which interrupts and deregisters this waiter too.
 */
export const requestStepUp = (
  action: StepUpAction,
  methods: ReadonlyArray<StepUpMethod> = ["passkey", "totp"],
  options?: { readonly signal?: AbortSignal },
): Promise<string> => Effect.runPromise(requestStepUpEffect(action, methods), options);

export const completeStepUp = (grant: string): void => {
  settle(grant);
};

export const cancelStepUp = (error: Error = new Error("Confirmation cancelled")): void => {
  failWaiters(error);
};

/**
 * One label per server action. The record is exhaustive over the domain
 * catalogue, so a new action fails the build until it has copy here.
 */
const STEP_UP_ACTION_LABELS = {
  "tenant-delete": "delete this tenant",
  "api-token-create": "create an API token",
  "api-token-revoke": "revoke this API token",
  "scim-token-create": "create a SCIM provisioning token",
  "mfa-enroll": "set up an authenticator app",
  "mfa-disable": "turn off multi-factor authentication",
  "mfa-regenerate": "replace your recovery codes",
  "email-change": "change your email address",
  "sessions-revoke-all": "sign out everywhere",
  "recovery-approve": "approve this account recovery",
  "recovery-key-reveal": "reveal this recovery key",
  "device-handover": "export this device handover archive",
  "backup-download": "download this tenant backup",
  "backup-pin": "change this backup's retention",
  "backup-delete": "delete this backup",
  "backup-restore": "restore this tenant from a backup",
  "cutover-export": "export this deployment with private keys",
  "cutover-import": "import devices and credentials from another deployment",
  "device-command": "run this device action",
  "android-disconnect": "disconnect Android Enterprise",
  "script-change": "change this script",
  "script-run": "run this script on your devices",
  "self-service-change": "change the Self Service portal",
  "restricted-software-change": "change this restricted software rule",
  "security-settings": "change endpoint-protection policy",
  "security-provider-change": "change an endpoint-security provider",
  "patch-policy-change": "change this patch policy",
  "billing-portal": "open the billing portal",
  "sso-policy": "change the tenant sign-in policy",
  "tenant-mfa-policy": "change the tenant MFA requirement",
  "scep-ca-rotate": "rotate the tenant SCEP identity",
  "scep-ca-import": "replace the tenant SCEP identity",
  "certificate-upload": "upload this certificate",
  "passkey-enroll": "add a passkey",
  "passkey-remove": "remove this passkey",
} satisfies Record<StepUpAction, string>;

export const stepUpActionLabel = (action: StepUpAction): string => STEP_UP_ACTION_LABELS[action];
