/**
 * Compatibility barrel for the historical enterprise facade.
 *
 * New code should import the narrow domain module it needs and resolve a
 * replaceable client through `~/lib/enterprise/context`.
 */
export * from "./enterprise/index";
