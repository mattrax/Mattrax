import type { VppUserAssignmentInfo } from "@mattrax/enterprise-domain/client";

/** A directory person holding an active or pending seat of one asset. */
export type VppFleetHolder = Pick<
  VppUserAssignmentInfo,
  "userId" | "userName" | "userEmail" | "clientUserId" | "state"
>;

/** Group active and pending user seats by Apple App Store id. */
export const vppFleetHolders = (
  assignments: ReadonlyArray<VppUserAssignmentInfo>,
): Map<string, ReadonlyArray<VppFleetHolder>> => {
  const byAsset = new Map<string, Array<VppFleetHolder>>();

  for (const assignment of assignments) {
    if (assignment.state !== "assigned" && assignment.state !== "pending") continue;

    const rows = byAsset.get(assignment.adamId) ?? [];
    rows.push({
      userId: assignment.userId,
      userName: assignment.userName ?? null,
      userEmail: assignment.userEmail,
      clientUserId: assignment.clientUserId,
      state: assignment.state,
    });
    byAsset.set(assignment.adamId, rows);
  }

  return byAsset;
};

type FleetSeatAsset = {
  readonly totalLicenses: number;
  readonly assignedLicenses?: number;
  readonly availableLicenses?: number;
  readonly assignedSeats?: number;
  readonly availableSeats?: number;
  readonly overAllocatedSeats?: number;
};

/** Purchased, assigned, available and over-allocated totals for one location. */
export const vppFleetTotals = (assets: ReadonlyArray<FleetSeatAsset>) =>
  assets.reduce(
    (sum, asset) => ({
      total: sum.total + asset.totalLicenses,
      assigned: sum.assigned + (asset.assignedSeats ?? asset.assignedLicenses ?? 0),
      available: sum.available + (asset.availableSeats ?? asset.availableLicenses ?? 0),
      over: sum.over + (asset.overAllocatedSeats ?? 0),
    }),
    { total: 0, assigned: 0, available: 0, over: 0 },
  );

/** Worst over-allocation first, then name; the fleet view's row order. */
export const sortVppFleetAssets = <
  A extends { readonly name: string; readonly overAllocatedSeats?: number },
>(
  assets: ReadonlyArray<A>,
) =>
  [...assets].sort((left, right) => {
    const over = (right.overAllocatedSeats ?? 0) - (left.overAllocatedSeats ?? 0);

    return over !== 0 ? over : left.name.localeCompare(right.name);
  });
