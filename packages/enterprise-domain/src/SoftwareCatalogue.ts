import { ApplicationId } from "@mattrax/crypto";
import { Schema } from "effect";
import {
  CatalogueCategory,
  CataloguePlatform,
  CatalogueReleaseArtifact,
  CatalogueReleaseSource,
  CatalogueTitle,
} from "@mattrax/software";
import { CatalogueUsageSummary } from "./catalogueState.js";
import { ApplicationPlatform, ApplicationSource } from "./Application.js";
import { NullableString } from "./Errors.js";

/**
 * The tenant-facing surface over the curated software catalogue.
 *
 * The catalogue itself lives in `@mattrax/software` and is shared by the API,
 * tests and documentation. These types are the HTTP contract only: they add
 * pagination, facet counts and the tenant's existing additions to a title.
 */

export const CatalogueSearchQuery = Schema.Struct({
  /** Free text over title, vendor, alias, category, description and identifiers. */
  q: Schema.optional(Schema.String),
  category: Schema.optional(CatalogueCategory),
  /** Titles that publish for this device platform (macOS, Windows, iOS…). */
  platform: Schema.optional(CataloguePlatform),
  /** Titles with at least one deployment carried by this MDM platform. */
  mdmPlatform: Schema.optional(ApplicationPlatform),
  limit: Schema.optional(Schema.Number),
  offset: Schema.optional(Schema.Number),
});

export type CatalogueSearchQuery = typeof CatalogueSearchQuery.Type;

export const CatalogueCategoryFacet = Schema.Struct({
  value: CatalogueCategory,
  label: Schema.String,
  count: Schema.Number,
});

export const CataloguePlatformFacet = Schema.Struct({
  value: CataloguePlatform,
  label: Schema.String,
  count: Schema.Number,
});

export type CataloguePlatformFacet = typeof CataloguePlatformFacet.Type;

/**
 * One catalogue method already added to this tenant.
 *
 * `pending` is set only by the dashboard's optimistic update; the API never
 * writes it.
 */
export const CatalogueAddition = Schema.Struct({
  titleId: Schema.String,
  methodId: Schema.String,
  applicationId: ApplicationId.schema,
  name: Schema.String,
  platform: ApplicationPlatform,
  source: ApplicationSource,
  /** Installer version the tenant added, when the catalogue recorded one. */
  version: Schema.optional(NullableString),
  /** Catalogue target version currently recorded on the application. */
  targetVersion: Schema.optional(NullableString),
  /** Devices the application reaches (assignments plus install provenance). */
  deviceCount: Schema.optional(Schema.Number),
  /** Devices reporting an installed version older than the target. */
  behindCount: Schema.optional(Schema.Number),
  createdAt: Schema.String,
  pending: Schema.optional(Schema.Boolean),
});

export type CatalogueAddition = typeof CatalogueAddition.Type;

/**
 * One release row from the versioned catalogue feed.
 *
 * The feed is global; these fields are the same facts every tenant sees. A
 * release is offered for a new install only when it is hash-pinned, a PKG and
 * tied to an expected signing team (see `installable` and `unavailableReason`).
 */
export const CatalogueReleaseView = Schema.Struct({
  id: Schema.String,
  titleId: Schema.String,
  methodId: Schema.String,
  source: CatalogueReleaseSource,
  caskToken: Schema.String,
  version: Schema.String,
  downloadUrl: Schema.String,
  sha256: Schema.NullOr(Schema.String),
  bundleId: Schema.String,
  minOsVersion: Schema.NullOr(Schema.String),
  signingTeamId: Schema.NullOr(Schema.String),
  signingTeamIdSource: Schema.NullOr(Schema.String),
  artifact: CatalogueReleaseArtifact,
  autoUpdates: Schema.Boolean,
  deprecated: Schema.Boolean,
  disabled: Schema.Boolean,
  deprecationReason: Schema.NullOr(Schema.String),
  uninstall: Schema.NullOr(
    Schema.Struct({
      bundleIds: Schema.Array(Schema.String),
      pkgutilIds: Schema.Array(Schema.String),
      paths: Schema.Array(Schema.String),
    }),
  ),
  releaseNotesUrl: Schema.NullOr(Schema.String),
  homepage: Schema.NullOr(Schema.String),
  sourceRevision: Schema.NullOr(Schema.String),
  fetchedAt: Schema.String,
  firstSeenAt: Schema.String,
  lastSeenAt: Schema.String,
  missingAt: Schema.NullOr(Schema.String),
  stale: Schema.Boolean,
  expired: Schema.Boolean,
  installable: Schema.Boolean,
  unavailableReason: Schema.NullOr(Schema.String),
});

export type CatalogueReleaseView = typeof CatalogueReleaseView.Type;

export const CatalogueReleaseFeedState = Schema.Struct({
  source: Schema.Struct({
    name: Schema.String,
    url: Schema.String,
    license: Schema.String,
  }),
  checkedAt: Schema.NullOr(Schema.String),
  status: Schema.Literals(["ok", "partial", "failed", "never"]),
  stale: Schema.Boolean,
  staleAfterDays: Schema.Number,
  expiredAfterDays: Schema.Number,
  origin: Schema.Literals(["live", "bundled"]),
});

export type CatalogueReleaseFeedState = typeof CatalogueReleaseFeedState.Type;

export const CatalogueSearchResponse = Schema.Struct({
  items: Schema.Array(CatalogueTitle),
  total: Schema.Number,
  limit: Schema.Number,
  offset: Schema.Number,
  facets: Schema.Struct({
    categories: Schema.Array(CatalogueCategoryFacet),
    platforms: Schema.Array(CataloguePlatformFacet),
  }),
  additions: Schema.Array(CatalogueAddition),
  /** When the bundled catalogue data was last checked against vendors. */
  verifiedAt: Schema.String,
  releaseFeed: CatalogueReleaseFeedState,
  catalogueUsage: CatalogueUsageSummary,
});

export type CatalogueSearchResponse = typeof CatalogueSearchResponse.Type;

export const CatalogueTitleResponse = Schema.Struct({
  title: CatalogueTitle,
  additions: Schema.Array(CatalogueAddition),
  verifiedAt: Schema.String,
  /** Versioned releases mapped to this title's methods, newest first. */
  releases: Schema.Array(CatalogueReleaseView),
  releaseFeed: CatalogueReleaseFeedState,
});

export type CatalogueTitleResponse = typeof CatalogueTitleResponse.Type;

export const AddCatalogueTitleRequest = Schema.Struct({
  methods: Schema.Array(
    Schema.Struct({
      methodId: Schema.String,
      /** Required for a Windows MSI whose ProductCode the vendor rotates. */
      productCode: Schema.optional(NullableString),
      /**
       * Required for Microsoft Store and MSIX methods. The catalogue stores a
       * Store product id, but the MDM nodes are keyed by Package Family Name.
       */
      packageFamilyName: Schema.optional(NullableString),
      /** Optional installer version; Windows MSI defaults to 1.0.0. */
      version: Schema.optional(NullableString),
      /**
       * Pin a specific feed release. Omit and set `channel: "latest"` to take
       * the newest installable release for this method at add time.
       */
      releaseId: Schema.optional(NullableString),
      channel: Schema.optional(Schema.Literals(["latest", "pinned"])),
    }),
  ),
});

export type AddCatalogueTitleRequest = typeof AddCatalogueTitleRequest.Type;

export const AddedCatalogueApplication = Schema.Struct({
  id: ApplicationId.schema,
  name: Schema.String,
  platform: ApplicationPlatform,
  methodId: Schema.String,
  /** The catalogue OS target, for example `macos` or `windows`. */
  target: Schema.String,
  /** False when the tenant already had this title/method. */
  created: Schema.Boolean,
  /** Feed release used for this application, when one was selected. */
  releaseId: Schema.optional(NullableString),
  /** Installer version recorded from the release, when one was selected. */
  version: Schema.optional(NullableString),
});

export type AddedCatalogueApplication = typeof AddedCatalogueApplication.Type;

export const AddCatalogueTitleResponse = Schema.Struct({
  applications: Schema.Array(AddedCatalogueApplication),
});

export type AddCatalogueTitleResponse = typeof AddCatalogueTitleResponse.Type;
