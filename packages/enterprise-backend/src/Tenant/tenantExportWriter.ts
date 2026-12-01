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
  /** True once the current array has at least one element. */
  readonly itemsWritten: boolean;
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
  itemsWritten: false,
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
 *
 * Pages of one array must be separated by a comma. `itemsWritten` tracks
 * whether the current array already has an element, including after a page
 * that legitimately produced no rows but had a next offset.
 */
export const writeExportStep = (
  db: EnterpriseDb,
  organization: EnterpriseOrganization,
  options: ExportOptions,
  r2: R2["Service"],
  prefix: string,
  state: ExportWriteState,
  now: Date,
  maxBytes?: number,
): Effect.Effect<ExportWriteStep, unknown> =>
  Effect.gen(function* () {
    const assertSize = (bytes: number) =>
      maxBytes !== undefined && bytes > maxBytes
        ? Effect.fail(
            new Error(
              `The export exceeded the ${Math.floor(maxBytes / 1024 / 1024)} MB restore limit. Reduce the tenant or split the export.`,
            ),
          )
        : Effect.void;

    /** Write a part and move to a new section or offset. */
    const commitText = (
      text: string,
      next: ExportSection,
      offset: number,
      itemsWritten: boolean,
      processed: number,
    ) =>
      Effect.gen(function* () {
        const key = artifactPartKey(prefix, state.parts);
        const written = new TextEncoder().encode(text).byteLength;
        const bytes = state.bytes + written;

        yield* assertSize(bytes);
        yield* putArtifactPart(r2, key, text);

        return {
          done: false as const,
          state: {
            ...state,
            section: next,
            offset,
            itemsWritten,
            parts: state.parts + 1,
            bytes,
            processed: state.processed + processed,
          },
          written,
        } satisfies ExportWriteStep;
      });

    /** Advance without writing a part (a page that produced no rows). */
    const skipPage = (
      next: ExportSection,
      offset: number,
      itemsWritten: boolean,
      processed: number,
    ) =>
      Effect.succeed({
        done: false,
        state: {
          ...state,
          section: next,
          offset,
          itemsWritten,
          processed: state.processed + processed,
        },
        written: 0,
      } satisfies ExportWriteStep);

    const finish = (text: string, processed: number) =>
      Effect.gen(function* () {
        const key = artifactPartKey(prefix, state.parts);
        const written = new TextEncoder().encode(text).byteLength;
        const bytes = state.bytes + written;

        yield* assertSize(bytes);
        yield* putArtifactPart(r2, key, text);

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

      return yield* commitText(text, "members", 0, false, 0).pipe(
        Effect.map((step) => ({ ...step, state: { ...step.state, first: false } })),
      );
    }

    if (state.section === "auditTruncated") {
      if (!options.includeAudit)
        return yield* skipPage("auditLog", 0, false, 0);

      const page = yield* readExportSectionPage(db, organization, "auditTruncated", 0, options);

      return yield* commitText(
        `,"auditTruncated":${JSON.stringify(Boolean(page.items[0]))}`,
        "auditLog",
        0,
        false,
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
        return yield* skipPage(after, 0, false, 0);
      }

      const text = `${state.first ? "" : ","}"enrollment":${JSON.stringify(item)}`;

      if (!after) return yield* finish(`${text}}`, 1);

      return yield* commitText(text, after, 0, false, 1).pipe(
        Effect.map((step) => ({ ...step, state: { ...step.state, first: false } })),
      );
    }

    const prefixText = state.offset === 0 ? `${state.first ? "" : ","}"${key}":[` : "";
    const separator = state.itemsWritten ? "," : "";
    const items = page.items.map((item) => JSON.stringify(item)).join(",");

    if (page.items.length === 0) {
      const after = nextSection(state.section);

      if (page.next !== null) {
        // An empty page is not the end of the section. Write the opener once,
        // then advance without closing the array.
        if (state.offset === 0)
          return yield* commitText(prefixText, state.section, page.next, false, 0).pipe(
            Effect.map((step) => ({ ...step, state: { ...step.state, first: false } })),
          );

        return yield* skipPage(state.section, page.next, state.itemsWritten, 0);
      }

      const closing = `${prefixText}]`;

      if (!after) return yield* finish(`${closing}}`, 0);

      return yield* commitText(closing, after, 0, false, 0).pipe(
        Effect.map((step) => ({ ...step, state: { ...step.state, first: false } })),
      );
    }

    const body = `${prefixText}${separator}${items}`;

    if (page.next === null) {
      const after = nextSection(state.section);

      if (!after) return yield* finish(`${body}]}`, page.items.length);

      return yield* commitText(`${body}]`, after, 0, false, page.items.length).pipe(
        Effect.map((step) => ({ ...step, state: { ...step.state, first: false } })),
      );
    }

    return yield* commitText(body, state.section, page.next, true, page.items.length).pipe(
      Effect.map((step) => ({ ...step, state: { ...step.state, first: false } })),
    );
  });
