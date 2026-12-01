/** Minimal shape the column helpers need from {@link MdmColumn}. */
export type ToggleableColumn = { readonly id: string };

/**
 * Custom-attribute columns shown by default on a fleet table.
 *
 * A tenant may define dozens of attributes, and one table column per visible
 * attribute (before the built-in columns) pushes the operational columns off
 * screen and bloats the header. The first few stay visible; the rest are
 * declared but hidden and remain available from the Columns menu.
 */
export const DEFAULT_VISIBLE_ATTRIBUTE_COLUMNS = 4;

/** Whether an attribute column at this declaration index starts hidden. */
export const attributeColumnHiddenByDefault = (index: number) =>
  index >= DEFAULT_VISIBLE_ATTRIBUTE_COLUMNS;

/**
 * Compute the next controlled visible-column ids for one checkbox toggle.
 *
 * The result is always derived from the externally owned id list, never from
 * the table's internal declaration defaults: a saved view must keep columns it
 * already selected when one more is toggled. Newly enabled columns stay in
 * declaration order.
 */
export const toggleVisibleColumnIds = (
  columns: ReadonlyArray<ToggleableColumn>,
  current: ReadonlyArray<string>,
  columnId: string,
  visible: boolean,
): string[] =>
  columns.flatMap((column) =>
    column.id === columnId
      ? visible
        ? [column.id]
        : []
      : current.includes(column.id)
        ? [column.id]
        : [],
  );
