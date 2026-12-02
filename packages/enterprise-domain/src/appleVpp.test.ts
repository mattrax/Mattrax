import { describe, expect, it } from "vitest";
import { appleAccountProblem, vppSeatCounts } from "./Apple.js";

describe("Apps & Books seat accounting", () => {
  it("counts local user and device seats against the purchased total", () => {
    expect(
      vppSeatCounts({
        totalLicenses: 10,
        reportedAssigned: 3,
        deviceSeats: 2,
        userSeats: 3,
      }),
    ).toEqual({ assignedSeats: 5, availableSeats: 5, overAllocatedSeats: 0 });
  });

  it("uses Apple's reported count when local rows lag it", () => {
    expect(
      vppSeatCounts({
        totalLicenses: 10,
        reportedAssigned: 8,
        deviceSeats: 1,
        userSeats: 2,
      }),
    ).toEqual({ assignedSeats: 8, availableSeats: 2, overAllocatedSeats: 0 });
  });

  it("reports an over-allocation instead of clamping availability to zero", () => {
    expect(
      vppSeatCounts({
        totalLicenses: 4,
        reportedAssigned: 2,
        deviceSeats: 3,
        userSeats: 3,
      }),
    ).toEqual({ assignedSeats: 6, availableSeats: 0, overAllocatedSeats: 2 });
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
