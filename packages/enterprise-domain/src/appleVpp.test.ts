import { describe, expect, it } from "vitest";
import { VPP_UNLIMITED_LICENCES, appleAccountProblem, vppSeatCounts } from "./Apple.js";

describe("Apps & Books seat accounting", () => {
  it("counts settled local seats against the purchased total", () => {
    expect(
      vppSeatCounts({
        totalLicenses: 10,
        reportedAssigned: 2,
        deviceSeats: 2,
        userAssignedSeats: 1,
        pendingSeats: 0,
        appleAvailableLicenses: 7,
        retiredLicenses: 0,
      }),
    ).toEqual({
      assignedSeats: 3,
      availableSeats: 7,
      overAllocatedSeats: 0,
      unlimited: false,
      retiredLicenses: 0,
    });
  });

  it("uses Apple's reported count when local rows lag it", () => {
    expect(
      vppSeatCounts({
        totalLicenses: 10,
        reportedAssigned: 8,
        deviceSeats: 1,
        userAssignedSeats: 2,
        pendingSeats: 0,
        appleAvailableLicenses: 2,
        retiredLicenses: 0,
      }),
    ).toEqual({
      assignedSeats: 8,
      availableSeats: 2,
      overAllocatedSeats: 0,
      unlimited: false,
      retiredLicenses: 0,
    });
  });

  it("reports an over-allocation instead of clamping availability to zero", () => {
    expect(
      vppSeatCounts({
        totalLicenses: 4,
        reportedAssigned: 2,
        deviceSeats: 3,
        userAssignedSeats: 3,
        pendingSeats: 0,
        appleAvailableLicenses: 0,
        retiredLicenses: 0,
      }),
    ).toEqual({
      assignedSeats: 6,
      availableSeats: 0,
      overAllocatedSeats: 2,
      unlimited: false,
      retiredLicenses: 0,
    });
  });

  it("counts pending reservations and subtracts them from Apple availability", () => {
    expect(
      vppSeatCounts({
        totalLicenses: 5,
        reportedAssigned: 2,
        deviceSeats: 1,
        userAssignedSeats: 0,
        pendingSeats: 1,
        appleAvailableLicenses: 3,
        retiredLicenses: 0,
      }),
    ).toMatchObject({ assignedSeats: 3, availableSeats: 2, overAllocatedSeats: 0 });
  });

  it("shows retired licences without treating them as free seats", () => {
    expect(
      vppSeatCounts({
        totalLicenses: 5,
        reportedAssigned: 1,
        deviceSeats: 0,
        userAssignedSeats: 0,
        pendingSeats: 0,
        appleAvailableLicenses: 1,
        retiredLicenses: 3,
      }),
    ).toMatchObject({ assignedSeats: 1, availableSeats: 1, retiredLicenses: 3 });
  });

  it("treats Apple's INT_MAX pool as unlimited", () => {
    expect(
      vppSeatCounts({
        totalLicenses: VPP_UNLIMITED_LICENCES,
        reportedAssigned: 12,
        deviceSeats: 0,
        userAssignedSeats: 0,
        pendingSeats: 0,
        appleAvailableLicenses: VPP_UNLIMITED_LICENCES,
        retiredLicenses: 0,
      }),
    ).toMatchObject({
      assignedSeats: 12,
      availableSeats: VPP_UNLIMITED_LICENCES,
      overAllocatedSeats: 0,
      unlimited: true,
    });
  });

  it("caps stored availability to the unassigned part of the pool", () => {
    expect(
      vppSeatCounts({
        totalLicenses: 1,
        reportedAssigned: 2,
        deviceSeats: 2,
        userAssignedSeats: 0,
        pendingSeats: 0,
        appleAvailableLicenses: 4,
        retiredLicenses: 0,
      }),
    ).toMatchObject({ assignedSeats: 2, availableSeats: 0, overAllocatedSeats: 1 });
  });

  it("uses local divergence when Apple's availability is stale", () => {
    expect(
      vppSeatCounts({
        totalLicenses: 5,
        reportedAssigned: 1,
        deviceSeats: 2,
        userAssignedSeats: 3,
        pendingSeats: 0,
        appleAvailableLicenses: 0,
        retiredLicenses: 0,
      }),
    ).toMatchObject({ assignedSeats: 5, availableSeats: 0, overAllocatedSeats: 0 });
  });
});

describe("Apple Account validation", () => {
  it("accepts an unset override and address-shaped accounts", () => {
    expect(appleAccountProblem(null)).toBeNull();
    expect(appleAccountProblem("  ")).toBeNull();
    expect(appleAccountProblem("alice@school.example")).toBeNull();
    expect(appleAccountProblem("alice@managed.appleid.example")).toBeNull();
  });

  it("rejects values that cannot be an Apple Account", () => {
    expect(appleAccountProblem("alice")).toMatch(/Apple Account address/);
    expect(appleAccountProblem("alice@")).toMatch(/Apple Account address/);
    expect(appleAccountProblem("alice @example.com")).toMatch(/Apple Account address/);
    expect(appleAccountProblem(`${"a".repeat(320)}@example.com`)).toMatch(/320/);
  });
});
