import { Effect } from "effect";
import type { R2 } from "@mattrax/enterprise-core";
import { artifactManifestKey, artifactPartKey, putArtifactManifest, putArtifactPart } from "./artifact.ts";
import {
  EXPORT_SECTION_KEYS,
  EXPORT_SECTIONS,
  exportBundleVersion,
  exportFilename,
  exportProfile,
  readExportSectionPage,
} from "./tenantExportStream.ts";
import type { ExportOptions, ExportSection } from "./tenantExportStream.ts";
import type { EnterpriseDb, EnterpriseOrganization } from "../schema.ts";

/** Resume state for a streamed export. Safe to persist in the job cursor. */
export type ExportWriteState = {
  readonly section: ExportSection;
  readonly offset: number;
  readonly parts: number;
  readonly bytes: number;
  /** True before the first property (the header) has been written. */
  readonly first: boolean;
  readonly processed: number;
  readonly filename: string;
};

export type ExportWriteStep = {
  readonly done: boolean;
  readonly state: ExportWriteState;
  /** Bytes appended by this step, for progress reporting. */
  readonly written: number;
};

export const initialExportWriteState = (
  organization: EnterpriseOrganization,
  now: Date,
  filename: string = exportFilename(organization, now),
): ExportWriteState => ({
  section: "header",
  offset: 0,
  parts: 0,
  bytes: 0,
  first: true,
  processed: 0,
  filename,
});

const sectionIndex = (section: ExportSection) => EXPORT_SECTIONS.indexOf(section);

const nextSection = (section: ExportSection): ExportSection | null =>
  EXPORT_SECTIONS[sectionIndex(section) + 1] ?? null;

/**
 * Serialise one bounded page and append it as an R2 part. The caller commits
 * the returned state to the job row before the next step, so a crash resumes
 * at the last fully written part rather than re-reading the tenant.
 */
export const writeExportStep = (
  db: EnterpriseDb,
  organization: EnterpriseOrganization,
  options: ExportOptions,
  r2: R2["Service"],
  prefix: string,
  state: ExportWriteState,
  now: Date,
): Effect.Effect<ExportWriteStep, unknown> =>
  Effect.gen(function* () {
    const append = (text: string, next: ExportSection, offset: number) =>
      Effect.gen(function* () {
        const key = artifactPartKey(prefix, state.parts);

        yield* putArtifactPart(r2, key, text);

        const written = new TextEncoder().encode(text).byteLength;

        return {
          done: false as const,
          state: {
            ...state,
            section: next,
            offset,
            parts: state.parts + 1,
            bytes: state.bytes + written,
          },
          written,
        } satisfies ExportWriteStep;
      });

    const finish = (text: string, processed: number) =>
      Effect.gen(function* () {
        const key = artifactPartKey(prefix, state.parts);

        yield* putArtifactPart(r2, key, text);

        const written = new TextEncoder().encode(text).byteLength;
        const bytes = state.bytes + written;
        const parts = Array.from({ length: state.parts + 1 }, (_, index) =>
          artifactPartKey(prefix, index),
        );

        yield* putArtifactManifest(r2, artifactManifestKey(prefix), {
          format: "mattrax.chunked-json",
          version: 1,
          parts,
          bytes,
          contentType: "application/json; charset=utf-8",
          filename: state.filename,
        });

        return {
          done: true,
          state: {
            ...state,
            offset: 0,
            parts: parts.length,
            bytes,
            processed: state.processed + processed,
          },
          written,
        } satisfies ExportWriteStep;
      });

    if (state.section === "header") {
      const text = `{"version":${exportBundleVersion},"exportedAt":${JSON.stringify(
        now.toISOString(),
      )},"tenant":${JSON.stringify(exportProfile(organization))}`;

      return yield* append(text, "members", 0).pipe(
        Effect.map((step) => ({ ...step, state: { ...step.state, first: false } })),
      );
    }

    if (state.section === "auditTruncated") {
      if (!options.includeAudit)
        return {
          done: false,
          state: { ...state, section: "auditLog", offset: 0 },
          written: 0,
        } satisfies ExportWriteStep;

      const page = yield* readExportSectionPage(db, organization, "auditTruncated", 0, options);

      return yield* append(
        `,"auditTruncated":${JSON.stringify(Boolean(page.items[0]))}`,
        "auditLog",
        0,
      );
    }

    const key =
      EXPORT_SECTION_KEYS[state.section as Exclude<ExportSection, "header" | "auditTruncated">];
    const page = yield* readExportSectionPage(
      db,
      organization,
      state.section,
      state.offset,
      options,
    );

    // `enrollment` is the only optional object section, not an array. An
    // absent enrollment is omitted rather than written as `null`.
    if (state.section === "enrollment") {
      const after = nextSection(state.section);
      const item = page.items[0];

      if (item === undefined) {
        if (!after) return yield* finish("}", 0);

        return {
          done: false,
          state: { ...state, section: after, offset: 0 },
          written: 0,
        } satisfies ExportWriteStep;
      }

      if (!after) return yield* finish(`${state.first ? "" : ","}"enrollment":${JSON.stringify(item)}}`, 1);

      return yield* append(
        `${state.first ? "" : ","}"enrollment":${JSON.stringify(item)}`,
        after,
        0,
      ).pipe(Effect.map((step) => ({ ...step, state: { ...step.state, first: false } })));
    }

    const prefixText = state.offset === 0 ? `${state.first ? "" : ","}"${key}":[` : "";

    if (page.items.length === 0 && state.offset === 0) {
      const text = `${prefixText}]`;
      const after = nextSection(state.section);

      // An empty last section still has to close the object; otherwise the
      // cursor would advance to a section that does not exist and loop.
      if (!after) return yield* finish(`${text}}`, 0);

      return yield* append(text, after, 0).pipe(
        Effect.map((step) => ({
          ...step,
          state: { ...step.state, first: false },
        })),
      );
    }

    const items = page.items.map((item) => JSON.stringify(item)).join(",");

    // The last page arrives at the end of the section. When that section is the
    // last one, close the object and write the manifest in the same step.
    const after = page.next === null ? nextSection(state.section) : null;

    if (after !== null) {
      const text = `${prefixText}${items}]`;

      return yield* append(text, after, 0).pipe(
        Effect.map((step) => ({
          ...step,
          state: {
            ...step.state,
            first: false,
            processed: state.processed + page.items.length,
          },
        })),
      );
    }

    // A page that is not the last one.
    if (page.next !== null) {
      const text = `${prefixText}${items}`;

      return yield* append(text, state.section, page.next).pipe(
        Effect.map((step) => ({
          ...step,
          state: {
            ...step.state,
            first: false,
            processed: state.processed + page.items.length,
          },
        })),
      );
    }

    // End of the final section: close the JSON object and write the manifest.
    return yield* finish(`${prefixText}${items}]}`, page.items.length);
  });
