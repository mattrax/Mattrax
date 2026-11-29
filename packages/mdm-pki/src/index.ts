/** The pkijs module, loaded once per isolate on first use. */
export type PkijsModule = typeof import("pkijs");

/** The asn1js module used to build ASN.1 values for pkijs. */
export type Asn1jsModule = typeof import("asn1js");

/** Install pkijs' WebCrypto engine once, before any key operation runs. */
const installEngine = (pkijs: PkijsModule): PkijsModule => {
  if (typeof crypto !== "undefined" && crypto.subtle !== undefined) {
    try {
      pkijs.getEngine();
    } catch {
      pkijs.setEngine("WebCrypto", crypto, crypto.subtle);
    }
  }

  return pkijs;
};

export type PkijsLoader = () => Promise<PkijsModule>;

/**
 * Build a lazy pkijs loader.
 *
 * Concurrent callers share one import. Only a successful module is retained:
 * a rejected chunk load is evicted so a transient deploy/cache failure is
 * retried by the next caller instead of failing every PKI operation for the
 * life of the isolate. Keeping this adapter Promise-based keeps the package
 * free of an Effect dependency for the SCEP and APNs helpers that import it.
 */
export const makePkijsLoader = (
  importModule: () => Promise<PkijsModule> = () => import("pkijs"),
): PkijsLoader => {
  let pending: Promise<PkijsModule> | undefined;

  return () => {
    if (pending) return pending;

    const current: Promise<PkijsModule> = importModule()
      .then(installEngine)
      .catch((error: unknown) => {
        // Only evict this attempt: a later caller may already own the slot.
        if (pending === current) pending = undefined;

        throw error;
      });

    pending = current;

    return current;
  };
};

const loadPkijsModule = makePkijsLoader();

/**
 * Load pkijs lazily and install its WebCrypto engine once. Keeping this adapter
 * in a small internal package lets APNs, Apple MDM and SCEP share the loader
 * without adding pkijs to the portable crypto root or duplicating engine setup.
 */
export const loadPkijs = (): Promise<PkijsModule> => loadPkijsModule();
