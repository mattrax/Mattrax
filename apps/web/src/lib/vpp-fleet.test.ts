import { describe, expect, it } from "vitest";
import type { VppUserAssignmentInfo } from "@mattrax/enterprise-domain/client";
import { sortVppFleetAssets, vppFleetHolders, vppFleetTotals } from "./vpp-fleet";

type FleetAsset = {
  adamId: string;
  name: string;
  totalLicenses: number;
  assignedLicenses: number;
  availableLicenses: number;
  assignedSeats?: number;
  availableSeats?: number;
  overAllocatedSeats?: number;
};

const asset = (overrides: Partial<FleetAsset>): FleetAsset => ({
  adamId: "1",
  name: "App",
  totalLicenses: 1,
  availableLicenses: 1,
  assignedLicenses: 0,
  ...overrides,
});

const assignment = (overrides: Partial<VppUserAssignmentInfo>): VppUserAssignmentInfo => ({
  userId: "user-1",
  userName: "Alice",
  userEmail: "alice@example.com",
  clientUserId: "alice@example.com",
  adamId: "1",
  state: "assigned",
  updatedAt: new Date().toISOString(),
  ...overrides,
});

describe("Apps & Books fleet view", () => {
  it("shows only active and pending user seats", () => {
    const holders = vppFleetHolders([
      assignment({ userId: "user-1" }),
      assignment({ userId: "user-2", state: "pending" }),
      assignment({ userId: "user-3", state: "revoked" }),
      assignment({ userId: "user-4", state: "failed" }),
    ]);

    expect(holders.get("1")?.map((row) => row.userId)).toEqual(["user-1", "user-2"]);
    expect(holders.get("1")?.[0]).toMatchObject({ userName: "Alice", state: "assigned" });
  });

  it("surfaces an over-allocation instead of hiding it in the available total", () => {
    const totals = vppFleetTotals([
      asset({ totalLicenses: 8, assignedSeats: 10, availableSeats: 0, overAllocatedSeats: 2 }),
      asset({ adamId: "2", totalLicenses: 4, assignedSeats: 1, availableSeats: 3 }),
    ]);

    expect(totals).toEqual({ total: 12, assigned: 11, available: 3, over: 2 });
  });

  it("orders the most over-allocated app first", () => {
    const rows = sortVppFleetAssets([
      asset({ adamId: "1", name: "Beta", overAllocatedSeats: 0 }),
      asset({ adamId: "2", name: "Alpha", overAllocatedSeats: 3 }),
      asset({ adamId: "3", name: "Another", overAllocatedSeats: 0 }),
    ]);

    expect(rows.map((row) => row.name)).toEqual(["Alpha", "Another", "Beta"]);
  });
});
