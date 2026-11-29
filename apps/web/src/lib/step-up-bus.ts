import { createSignal } from "solid-js";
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
  readonly resolve: (grant: string) => void;
  readonly reject: (error: Error) => void;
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

let waiters: Array<{ resolve: (grant: string) => void; reject: (error: Error) => void }> = [];

export const pendingStepUp = pending;

/**
 * Ask the UI to collect a step-up. Resolves with a grant once the user
 * completes a factor; rejects when they cancel. Concurrent requests for the
 * same action share one dialog and all resolve with the resulting grant, so a
 * bulk device action cannot hang on a single waiter slot.
 */
export const requestStepUp = (
  action: StepUpAction,
  methods: ReadonlyArray<StepUpMethod> = ["passkey", "totp"],
) =>
  new Promise<string>((resolve, reject) => {
    const existing = stepUpGrant(action);

    if (existing) {
      resolve(existing);

      return;
    }

    if (pendingAction === action) {
      waiters.push({ resolve, reject });

      return;
    }

    if (pendingAction !== null) {
      reject(new Error("Another confirmation is already open"));

      return;
    }

    pendingAction = action;
    waiters = [{ resolve, reject }];
    setPending({ action, methods, resolve, reject });
  });

export const completeStepUp = (grant: string) => {
  const current = pending();

  if (!current) return;
  const pendingWaiters = waiters;
  waiters = [];
  pendingAction = null;
  setPending(null);

  for (const waiter of pendingWaiters) waiter.resolve(grant);
};

export const cancelStepUp = (error: Error = new Error("Confirmation cancelled")) => {
  const current = pending();

  if (!current) return;
  const pendingWaiters = waiters;
  waiters = [];
  pendingAction = null;
  setPending(null);

  for (const waiter of pendingWaiters) waiter.reject(error);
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
  "restricted-software-change": "change this restricted software rule",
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
