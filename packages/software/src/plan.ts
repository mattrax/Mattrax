import { CATALOGUE_DEPLOYMENT_KIND_LABELS, CATALOGUE_PLATFORM_LABELS } from "./schema.js";
import type { CatalogueDeployment, CatalogueTitle } from "./schema.js";
import {
  catalogueMethodAvailability,
  catalogueVendorUrlCaveat,
  catalogueMethodUsesVendorUrl,
  isCatalogueProductCode,
  methodName,
  normaliseCatalogueProductCode,
} from "./availability.js";
import { isCatalogueSha256 } from "./releases.js";
import { catalogueTitleById } from "./search.js";
import { CATALOGUE_TITLES } from "./titles.js";

/**
 * Turning a catalogue title into tenant application rows.
 *
 * This module is deliberately unaware of Effect and the HTTP contract: it is a
 * pure plan the API validates and writes, and the tests can exercise without a
 * database. It must never claim a deployment the existing delivery pipeline
 * cannot perform.
 */

export type CatalogueReleaseSelection = {
  readonly id: string;
  readonly version: string;
  readonly downloadUrl: string;
  readonly sha256: string | null;
  readonly minOsVersion: string | null;
};

export type CatalogueMethodSelection = {
  readonly methodId: string;
  /** Required when the method reports `needs-product-code`. */
  readonly productCode?: string;
  /**
   * Required for Store/MSIX delivery. The catalogue carries a Store product
   * id, but the MDM nodes are keyed by package family name.
   */
  readonly packageFamilyName?: string;
  /** Optional installer version, particularly for a Windows MSI. */
  readonly version?: string;
  /**
   * A release resolved from the catalogue feed. It overrides the method's
   * static vendor URL and pins the installer to the feed's version and digest.
   */
  readonly release?: CatalogueReleaseSelection;
};

export type PlannedCatalogueApplication = {
  readonly methodId: string;
  readonly platform: "apple" | "win" | "android";
  readonly target: string;
  readonly kind: string;
  readonly name: string;
  readonly source: "manifest" | "store" | "upload";
  readonly bundleId: string;
  readonly manifestUrl: string | null;
  readonly storeId: string | null;
  readonly version: string | null;
  readonly sha256: string | null;
  readonly minOsVersion: string | null;
  readonly releaseId: string | null;
  readonly notes: string;
};

export type CataloguePlan =
  | { readonly ok: true; readonly applications: ReadonlyArray<PlannedCatalogueApplication> }
  | { readonly ok: false; readonly problem: string };

/**
 * Names must stay distinguishable when two methods share an OS target, for
 * example Slack's macOS App Store listing and macOS upload method. The target
 * alone was not enough; the kind disambiguates.
 */
const applicationName = (title: CatalogueTitle, method: CatalogueDeployment) => {
  const sameTarget = title.deployments.filter(
    (deployment) => deployment.target === method.target,
  ).length;
  const targetLabel = CATALOGUE_PLATFORM_LABELS[method.target];

  if (sameTarget > 1)
    return (
      title.name + " (" + targetLabel + " · " + CATALOGUE_DEPLOYMENT_KIND_LABELS[method.kind] + ")"
    );

  const targets = new Set(title.deployments.map((deployment) => deployment.target));

  return targets.size > 1 ? title.name + " (" + targetLabel + ")" : title.name;
};

const provenanceNotes = (title: CatalogueTitle, method: CatalogueDeployment) =>
  [
    "From the Mattrax software catalogue: " + title.name + " (" + title.id + "/" + method.id + ").",
    title.notes,
    method.note,
    catalogueMethodUsesVendorUrl(method) ? catalogueVendorUrlCaveat(method.kind) : undefined,
  ]
    .filter(Boolean)
    .join(" ")
    .slice(0, 2400);

/**
 * Validate a set of selected methods and produce the application rows to write.
 *
 * A method that needs an upload is allowed: the application row is created with
 * `source: upload` and the detail page asks for the signed package. A method
 * that the pipeline cannot deliver at all is rejected, not silently queued.
 */
export const planCatalogueAddition = (input: {
  readonly titleId: string;
  readonly methods: ReadonlyArray<CatalogueMethodSelection>;
  readonly titles?: ReadonlyArray<CatalogueTitle>;
}): CataloguePlan => {
  const title =
    (input.titles ?? CATALOGUE_TITLES).find((candidate) => candidate.id === input.titleId) ??
    (input.titles ? undefined : catalogueTitleById(input.titleId));

  if (!title) return { ok: false, problem: "Software catalogue title not found" };

  if (input.methods.length === 0)
    return { ok: false, problem: "Choose at least one deployment method" };

  const seen = new Set<string>();
  const applications: PlannedCatalogueApplication[] = [];

  for (const selection of input.methods) {
    if (seen.has(selection.methodId))
      return { ok: false, problem: "Each deployment method can only be chosen once" };

    seen.add(selection.methodId);

    const found = title.deployments.find((candidate) => candidate.id === selection.methodId);

    if (!found)
      return {
        ok: false,
        problem: '"' + title.name + '" has no deployment method "' + selection.methodId + '"',
      };

    const suppliedFamilyName = selection.packageFamilyName?.trim();
    const method: CatalogueDeployment =
      suppliedFamilyName && (found.kind === "windows-store" || found.kind === "windows-msix")
        ? { ...found, packageFamilyName: suppliedFamilyName }
        : found;

    const availability = catalogueMethodAvailability(method);

    if (availability.status === "unsupported")
      return { ok: false, problem: methodName(method) + ": " + availability.reason };

    let productCode: string | null = null;

    if (availability.status === "needs-product-code") {
      const supplied = selection.productCode?.trim() ?? "";

      if (!supplied)
        return {
          ok: false,
          problem: methodName(method) + ": enter the MSI ProductCode from the vendor package",
        };

      if (!isCatalogueProductCode(supplied))
        return {
          ok: false,
          problem:
            "The MSI ProductCode must be a balanced GUID, for example {00000000-0000-0000-0000-000000000000}",
        };

      productCode = normaliseCatalogueProductCode(supplied);
    }

    let release: CatalogueReleaseSelection | null = null;

    if (selection.release) {
      if (method.kind !== "apple-pkg")
        return {
          ok: false,
          problem: methodName(method) + ": a versioned release only applies to a macOS PKG method",
        };

      const candidate = selection.release;

      if (!candidate.id.trim() || !candidate.version.trim())
        return { ok: false, problem: methodName(method) + ": the release is missing its identity" };

      if (!candidate.downloadUrl.startsWith("https://"))
        return {
          ok: false,
          problem: methodName(method) + ": the release download URL is not HTTPS",
        };

      if (!isCatalogueSha256(candidate.sha256))
        return {
          ok: false,
          problem:
            methodName(method) +
            ": the release has no SHA-256, so Mattrax cannot pin the downloaded package",
        };

      release = candidate;
    }

    if (availability.status === "needs-release" && !release)
      return {
        ok: false,
        problem: methodName(method) + ": choose a catalogue release before adding this method",
      };

    const version = (release?.version ?? selection.version?.trim().slice(0, 128)) || null;
    const releaseFields = {
      sha256: release?.sha256 ?? null,
      minOsVersion: release?.minOsVersion ?? null,
      releaseId: release?.id ?? null,
    };

    switch (method.kind) {
      case "apple-app-store":
        applications.push({
          methodId: method.id,
          kind: method.kind,
          platform: "apple",
          target: method.target,
          name: applicationName(title, method),
          source: "store",
          bundleId: method.bundleId!,
          manifestUrl: null,
          storeId: method.storeId!,
          version,
          ...releaseFields,
          notes: provenanceNotes(title, method),
        });
        break;
      case "apple-pkg": {
        const manifestUrl = release?.downloadUrl ?? method.url;

        if (!manifestUrl)
          return {
            ok: false,
            problem: methodName(method) + ": choose a catalogue release before adding this method",
          };

        applications.push({
          methodId: method.id,
          kind: method.kind,
          platform: "apple",
          target: method.target,
          name: applicationName(title, method),
          source: "manifest",
          bundleId: method.bundleId!,
          manifestUrl,
          storeId: null,
          version,
          ...releaseFields,
          notes: provenanceNotes(title, method),
        });
        break;
      }
      case "apple-upload":
        applications.push({
          methodId: method.id,
          kind: method.kind,
          platform: "apple",
          target: method.target,
          name: applicationName(title, method),
          source: "upload",
          bundleId: method.bundleId!,
          manifestUrl: null,
          storeId: null,
          version,
          ...releaseFields,
          notes: provenanceNotes(title, method),
        });
        break;
      case "windows-msi":
        applications.push({
          methodId: method.id,
          kind: method.kind,
          platform: "win",
          target: method.target,
          name: applicationName(title, method),
          source: "manifest",
          bundleId: productCode ?? method.productCode ?? "",
          manifestUrl: method.url!,
          storeId: null,
          version: version ?? "1.0.0",
          ...releaseFields,
          notes: provenanceNotes(title, method),
        });
        break;
      case "windows-store":
        if (!method.packageFamilyName)
          return {
            ok: false,
            problem:
              methodName(method) +
              " needs a Package Family Name; the Microsoft Store product id cannot be installed over MDM",
          };

        applications.push({
          methodId: method.id,
          kind: method.kind,
          platform: "win",
          target: method.target,
          name: applicationName(title, method),
          source: "store",
          // The CSP node is keyed by PFN; keep the product id alongside it.
          bundleId: method.packageFamilyName,
          manifestUrl: null,
          storeId: method.microsoftStoreId ?? null,
          version,
          ...releaseFields,
          notes: provenanceNotes(title, method),
        });
        break;
      case "windows-msix":
        if (!method.packageFamilyName)
          return {
            ok: false,
            problem:
              methodName(method) +
              " needs a Package Family Name so Windows can address the HostedInstall node",
          };

        applications.push({
          methodId: method.id,
          kind: method.kind,
          platform: "win",
          target: method.target,
          name: applicationName(title, method),
          source: "manifest",
          bundleId: method.packageFamilyName,
          manifestUrl: method.url!,
          storeId: null,
          version,
          ...releaseFields,
          notes: provenanceNotes(title, method),
        });
        break;
      case "windows-exe":
        return {
          ok: false,
          problem:
            methodName(method) +
            " needs install/uninstall commands and detection rules. Add a Win32 installer on the application instead of adding this catalogue method directly.",
        };
      case "android-play":
        applications.push({
          methodId: method.id,
          kind: method.kind,
          platform: "android",
          target: method.target,
          name: applicationName(title, method),
          source: "store",
          bundleId: method.packageName!,
          manifestUrl: null,
          storeId: null,
          version,
          ...releaseFields,
          notes: provenanceNotes(title, method),
        });
        break;
      default:
        return {
          ok: false,
          problem: methodName(method) + " cannot be deployed by Mattrax yet",
        };
    }
  }

  return { ok: true, applications };
};
