import catalogueJson from "./endpointCatalogue.json" with { type: "json" };

/**
 * The curated endpoint-protection catalogue.
 *
 * One JSON file is the only source of truth: the server imports it for
 * matching and labels, and the macOS collector embeds the same bytes with
 * `include_str!`. Adding a product is a data change, not a code change, and the
 * agent can never claim a vendor the server does not know.
 *
 * A team id list is evidence, not a guess: an empty list means the vendor's
 * signing identity is not catalogued yet, so a signature is reported as
 * "unknown" rather than "verified" or "mismatch".
 */
export type EndpointCatalogueProduct = {
  readonly id: string;
  readonly name: string;
  readonly vendor: string;
  readonly bundleIds: ReadonlyArray<string>;
  readonly executables: ReadonlyArray<string>;
  readonly launchdLabels: ReadonlyArray<string>;
  /** Directories a running process must live under; a matching basename elsewhere is not evidence. */
  readonly installPaths?: ReadonlyArray<string>;
  readonly teamIds: ReadonlyArray<string>;
};

type CatalogueFile = {
  readonly version: number;
  readonly products: ReadonlyArray<EndpointCatalogueProduct>;
  readonly securityNameHints: ReadonlyArray<string>;
};

const catalogue = catalogueJson as CatalogueFile;

export const ENDPOINT_CATALOGUE_VERSION = catalogue.version;

export const ENDPOINT_CATALOGUE_PRODUCTS: ReadonlyArray<EndpointCatalogueProduct> =
  catalogue.products;

const byId = new Map(ENDPOINT_CATALOGUE_PRODUCTS.map((product) => [product.id, product]));

export const endpointCatalogueProduct = (id: string): EndpointCatalogueProduct | null =>
  byId.get(id.trim()) ?? null;

const normalise = (value: string | null | undefined): string =>
  (value ?? "").trim().toLowerCase();

/** Match by exact bundle identifier (case-insensitive, as macOS treats them). */
export const matchEndpointProductByBundleId = (
  bundleId: string | null | undefined,
): EndpointCatalogueProduct | null => {
  const wanted = normalise(bundleId);

  if (wanted === "") return null;

  for (const product of ENDPOINT_CATALOGUE_PRODUCTS)
    if (product.bundleIds.some((candidate) => normalise(candidate) === wanted)) return product;

  return null;
};

/** Match by executable base name, so a full path from `ps` is accepted. */
export const matchEndpointProductByExecutable = (
  executable: string | null | undefined,
): EndpointCatalogueProduct | null => {
  const raw = (executable ?? "").trim();

  if (raw === "") return null;

  const base = raw.split("/").pop() ?? raw;
  const wanted = normalise(base);

  for (const product of ENDPOINT_CATALOGUE_PRODUCTS)
    if (
      product.executables.some((candidate) => {
        const candidateBase = candidate.split("/").pop() ?? candidate;

        return normalise(candidateBase) === wanted;
      })
    )
      return product;

  return null;
};

export const matchEndpointProductByName = (
  name: string | null | undefined,
): EndpointCatalogueProduct | null => {
  const wanted = normalise(name);

  if (wanted === "") return null;

  for (const product of ENDPOINT_CATALOGUE_PRODUCTS)
    if (normalise(product.name) === wanted) return product;

  return null;
};

export const matchEndpointProductByInstallPath = (
  executable: string | null | undefined,
): EndpointCatalogueProduct | null => {
  const wanted = normalise(executable);

  if (wanted === "") return null;

  for (const product of ENDPOINT_CATALOGUE_PRODUCTS)
    if (
      (product.installPaths ?? []).some((root) => {
        const path = normalise(root);

        return path !== "" && (wanted === path || wanted.startsWith(path + "/"));
      })
    )
      return product;

  return null;
};

export const matchEndpointProductByLaunchdLabel = (
  label: string | null | undefined,
): EndpointCatalogueProduct | null => {
  const wanted = normalise(label);

  if (wanted === "") return null;

  for (const product of ENDPOINT_CATALOGUE_PRODUCTS)
    if (product.launchdLabels.some((candidate) => normalise(candidate) === wanted)) return product;

  return null;
};

/**
 * Match whatever evidence a collector sent. Bundle id is the strongest signal,
 * then the catalogue id, then the executable name.
 */
export const matchEndpointCatalogueProduct = (input: {
  readonly id?: string | null;
  readonly bundleId?: string | null;
  readonly executable?: string | null;
  readonly launchdLabel?: string | null;
}): EndpointCatalogueProduct | null => {
  // A supplied bundle id is the strongest evidence; if it does not match we do
  // not fall back to a bare executable name, which would let a process claim a
  // vendor it is not.
  if (normalise(input.bundleId) !== "") return matchEndpointProductByBundleId(input.bundleId);

  return (
    matchEndpointProductByInstallPath(input.executable) ??
    matchEndpointProductByExecutable(input.executable) ??
    matchEndpointProductByLaunchdLabel(input.launchdLabel) ??
    (input.id ? endpointCatalogueProduct(input.id) : null)
  );
};

/**
 * Does a name look like endpoint protection without matching a known vendor?
 * An unknown product is reported, never claimed: the device page says
 * "unverified", not "protected".
 */
export const looksLikeEndpointSecurityProduct = (name: string | null | undefined): boolean => {
  const value = normalise(name);

  if (value === "") return false;

  return catalogue.securityNameHints.some((hint) => value.includes(hint));
};

export const ENDPOINT_SIGNATURE_STATUSES = ["verified", "mismatch", "unknown"] as const;

export type EndpointSignatureStatus = (typeof ENDPOINT_SIGNATURE_STATUSES)[number];

/**
 * Compare the team id a device read from the bundle signature with the
 * catalogue. A known vendor with a different (or missing) team id is a
 * mismatch and must not count as protection.
 */
export const endpointSignatureStatus = (
  product: EndpointCatalogueProduct,
  teamId: string | null | undefined,
): EndpointSignatureStatus => {
  const expected = product.teamIds.map(normalise).filter((value) => value !== "");

  if (expected.length === 0) return "unknown";

  const actual = normalise(teamId);

  if (actual === "") return "mismatch";

  return expected.includes(actual) ? "verified" : "mismatch";
};

export type ReportedEndpointProduct = {
  readonly catalogueId: string | null;
  readonly known: boolean;
  readonly name: string;
  readonly vendor: string | null;
  readonly bundleId: string | null;
  readonly executable: string | null;
  readonly version: string | null;
  readonly installed: boolean;
  readonly running: boolean;
  readonly teamId: string | null;
  readonly signature: EndpointSignatureStatus;
};

/**
 * Normalise one product a collector reported. Names and vendors come from the
 * catalogue, never from the payload, so a compromised or buggy agent cannot
 * label an arbitrary process as a known product.
 */
export const resolveReportedEndpointProduct = (input: {
  readonly id?: string | null;
  readonly name?: string | null;
  readonly bundleId?: string | null;
  readonly executable?: string | null;
  readonly version?: string | null;
  readonly installed?: boolean;
  readonly running?: boolean;
  readonly teamId?: string | null;
}): ReportedEndpointProduct => {
  const product = matchEndpointCatalogueProduct(input);
  const reportedName = (input.name ?? "").trim();
  const reportedExecutable = (input.executable ?? "").trim();
  const known = product !== null;
  const name = product?.name ?? (reportedName || reportedExecutable || "Unknown security product");

  return {
    catalogueId: product?.id ?? null,
    known,
    name,
    vendor: product?.vendor ?? null,
    bundleId: (input.bundleId ?? "").trim() || null,
    executable: reportedExecutable || null,
    version: (input.version ?? "").trim() || null,
    installed: input.installed ?? true,
    running: input.running ?? false,
    teamId: (input.teamId ?? "").trim() || null,
    signature: product ? endpointSignatureStatus(product, input.teamId) : "unknown",
  };
};
