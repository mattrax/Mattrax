import { describe, it } from "vite-plus/test";
import { ServicesWorld } from "./services-world";
import type { Action } from "./services-world";

/** Shrunk failures the model test found, replayed as named actions so they survive changes to `choices()`. */
const replay = async (actions: readonly Action[]) => {
  const world = await ServicesWorld.open(7);
  try {
    world.checkInvariants();
    for (const action of actions) {
      await world.apply(action);
      world.checkInvariants();
    }
  } finally {
    world.close();
  }
};

describe("Cloud Services regressions", () => {
  it("returns the same link to two concurrent completions of one approval", async () => {
    await replay([
      { kind: "approve", user: "bob", org: "personal", server: 3 },
      { kind: "completeRace", approval: 0 },
    ]);
  });

  it("removes the $10 item from a subscription paid at Checkout whose link never completed", async () => {
    await replay([
      { kind: "approve", user: "alice", org: "acme", server: 0 },
      { kind: "checkout", checkout: 0, pay: true },
      { kind: "cron" },
    ]);
  });

  it("starts no second Checkout once the first is paid, before its webhook arrives", async () => {
    await replay([
      { kind: "approve", user: "alice", org: "acme", server: 0 },
      { kind: "checkout", checkout: 0, pay: true },
      { kind: "approve", user: "alice", org: "acme", server: 1 },
      { kind: "cron" },
    ]);
  });

  it("cancels the duplicate subscription when two open Checkouts are both paid", async () => {
    await replay([
      { kind: "approve", user: "alice", org: "acme", server: 0 },
      { kind: "approve", user: "alice", org: "acme", server: 1 },
      { kind: "checkout", checkout: 0, pay: true },
      { kind: "checkout", checkout: 1, pay: true },
      { kind: "cron" },
    ]);
  });

  it("cancels the newer subscription when two Checkouts opened while the first subscription was unpaid are both paid", async () => {
    await replay([
      { kind: "approve", user: "alice", org: "acme", server: 0 },
      { kind: "addBilling", user: "alice" },
      { kind: "approve", user: "alice", org: "acme", server: 0 },
      { kind: "checkout", checkout: 0, pay: true },
      { kind: "cron" },
      { kind: "subscriptionStatus", subscription: "sub_000005", status: "unpaid" },
      { kind: "webhook", event: "evt_000011", mode: "deliver" },
      { kind: "approve", user: "alice", org: "acme", server: 0 },
      { kind: "checkout", checkout: 3, pay: true },
      { kind: "checkout", checkout: 1, pay: true },
      { kind: "cron" },
    ]);
  });

  it("keeps one self-hosted item when the self-hosted price changes under a paying organisation", async () => {
    await replay([
      { kind: "approve", user: "alice", org: "acme", server: 0 },
      { kind: "checkout", checkout: 0, pay: true },
      { kind: "finish", approval: 0, user: "alice" },
      { kind: "complete", approval: 0, signer: 0, code: "latest", attest: true },
      { kind: "cron" },
      { kind: "repriceAndDeploy" },
      { kind: "approve", user: "alice", org: "acme", server: 1 },
      { kind: "complete", approval: 1, signer: 1, code: "latest", attest: true },
      { kind: "cron" },
    ]);
  });

  it("sends each APNs expiry notice once, however many times the cron runs", async () => {
    await replay([
      { kind: "approve", user: "bob", org: "personal", server: 2 },
      { kind: "complete", approval: 0, signer: 2, code: "latest", attest: true },
      { kind: "heartbeat", link: 0, devices: 4, apns: "expired" },
      { kind: "cron" },
      { kind: "cron" },
    ]);
  });

  it("notices a renewed APNs certificate's new expiry", async () => {
    await replay([
      { kind: "approve", user: "bob", org: "personal", server: 2 },
      { kind: "complete", approval: 0, signer: 2, code: "latest", attest: true },
      { kind: "heartbeat", link: 0, devices: 4, apns: "month" },
      { kind: "cron" },
      { kind: "heartbeat", link: 0, devices: 4, apns: "later" },
      { kind: "advance", seconds: 31 * 86_400 },
      { kind: "cron" },
    ]);
  });

  it("does not notice an APNs expiry again when the server briefly reports no certificate", async () => {
    await replay([
      { kind: "approve", user: "bob", org: "personal", server: 2 },
      { kind: "complete", approval: 0, signer: 2, code: "latest", attest: true },
      { kind: "heartbeat", link: 0, devices: 5, apns: "soon" },
      { kind: "cron" },
      { kind: "heartbeat", link: 0, devices: 0, apns: "none" },
      { kind: "heartbeat", link: 0, devices: 5, apns: "soon" },
      { kind: "cron" },
      { kind: "heartbeat", link: 0, devices: 5, apns: "month" },
      { kind: "cron" },
      { kind: "heartbeat", link: 0, devices: 5, apns: "soon" },
      { kind: "cron" },
    ]);
  });

  it("accepts the newest code after the approver finishes twice", async () => {
    await replay([
      { kind: "approve", user: "bob", org: "personal", server: 0 },
      { kind: "checkout", checkout: 0, pay: true },
      { kind: "finish", approval: 0, user: "bob" },
      { kind: "finish", approval: 0, user: "bob" },
      { kind: "complete", approval: 0, signer: 0, code: "latest", attest: true },
    ]);
  });
});
