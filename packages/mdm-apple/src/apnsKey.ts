/**
 * The APNs private-key schema lives with the other crypto primitives so backend
 * storage boundaries can decode it without importing the full management
 * composition.
 */
export { ApnsPrivateKeyJwk } from "@mattrax/crypto";
