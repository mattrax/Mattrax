/** The delete dialog accepts the tenant name, case-sensitively, ignoring outer whitespace. */
export const deleteTenantConfirmationMatches = (tenantName: string, typed: string): boolean => {
  const expected = tenantName.trim();

  return expected.length > 0 && typed.trim() === expected;
};
