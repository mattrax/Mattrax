import { Schema } from "effect";
import type { Collection, Property, PropertyEnumValue, PropertyType } from "./catalog.ts";
import { cleanText, fetchJson, slugify, SourceError } from "./util.ts";

const RELEASE = "https://github.com/royklo/IntuneSettingsCatalogData/releases/download/latest";

/**
 * Entries in the release's `settings.json` / `categories.json`. Both files are
 * generated from Microsoft Graph, whose schema is the contract for these
 * optional fields; the Schemas below are the parse boundary for the release.
 */
/**
 * Graph serialises an absent optional member as explicit `null`, not as a
 * missing key. The release files therefore use `null` for most optional
 * strings, numbers and nested objects; treat both spellings as absent.
 */
const optionalNullableString = Schema.optional(Schema.NullOr(Schema.String));

const optionalNullableNumber = Schema.optional(Schema.NullOr(Schema.Number));

const WindowsOption = Schema.Struct({
  optionValue: Schema.optional(
    Schema.NullOr(Schema.Struct({ value: Schema.optional(Schema.Unknown) })),
  ),
  itemId: optionalNullableString,
  name: optionalNullableString,
  displayName: optionalNullableString,
  description: optionalNullableString,
});

type WindowsOption = Schema.Schema.Type<typeof WindowsOption>;

const WindowsSetting = Schema.Struct({
  "@odata.type": optionalNullableString,
  name: optionalNullableString,
  id: optionalNullableString,
  displayName: optionalNullableString,
  description: optionalNullableString,
  baseUri: optionalNullableString,
  offsetUri: optionalNullableString,
  valueDefinition: Schema.optional(
    Schema.NullOr(
      Schema.Struct({
        "@odata.type": optionalNullableString,
        minimumValue: optionalNullableNumber,
        maximumValue: optionalNullableNumber,
      }),
    ),
  ),
  options: Schema.optional(Schema.NullOr(Schema.Array(WindowsOption))),
  defaultValue: Schema.optional(
    Schema.NullOr(Schema.Struct({ value: Schema.optional(Schema.Unknown) })),
  ),
  defaultOptionId: optionalNullableString,
  applicability: Schema.optional(
    Schema.NullOr(
      Schema.Struct({
        platform: optionalNullableString,
        configurationServiceProviderVersion: optionalNullableString,
        minimumSupportedVersion: optionalNullableString,
      }),
    ),
  ),
  categoryId: optionalNullableString,
  infoUrls: Schema.optional(Schema.NullOr(Schema.Array(Schema.String))),
});

type WindowsSetting = Schema.Schema.Type<typeof WindowsSetting>;

const WindowsCategory = Schema.Struct({
  id: Schema.String,
  displayName: optionalNullableString,
  rootCategoryId: optionalNullableString,
});

type WindowsCategory = Schema.Schema.Type<typeof WindowsCategory>;

const WindowsSettings = Schema.Array(WindowsSetting);

const WindowsCategories = Schema.Array(WindowsCategory);

const decodeCatalogFile = <A>(
  schema: Schema.ConstraintDecoder<A>,
  value: unknown,
  file: string,
): A => {
  try {
    return Schema.decodeUnknownSync(schema)(value);
  } catch (cause) {
    throw new SourceError(RELEASE, `${file} does not match the Settings Catalog shape`, cause);
  }
};

/** Decode both release files at the fetch boundary; malformed entries fail here. */
export const parseWindowsCatalog = (
  settings: unknown,
  categories: unknown,
): {
  readonly settings: ReadonlyArray<WindowsSetting>;
  readonly categories: ReadonlyArray<WindowsCategory>;
} => ({
  settings: decodeCatalogFile(WindowsSettings, settings, "settings.json"),
  categories: decodeCatalogFile(WindowsCategories, categories, "categories.json"),
});

interface WindowsGroup {
  name: string;
  root: string;
  properties: Property[];
}

const isChoice = (type: string): boolean =>
  type.includes("ChoiceSettingDefinition") || type.includes("ChoiceSettingCollectionDefinition");

const isCollection = (type: string): boolean => type.includes("CollectionDefinition");

const mapType = (setting: WindowsSetting): PropertyType => {
  const type = setting["@odata.type"] ?? "";

  if (isChoice(type)) return "enum";

  if (type.includes("SettingGroupCollectionDefinition")) return "dictionary";

  if (isCollection(type)) return "array";

  const definition = setting.valueDefinition?.["@odata.type"] ?? "";

  if (definition.includes("Boolean")) return "boolean";

  if (definition.includes("Integer")) return "integer";

  if (definition.includes("String")) return "string";

  if (definition.includes("DateTime")) return "date";

  return "unknown";
};

const enumValues = (setting: WindowsSetting): PropertyEnumValue[] | undefined => {
  if (!setting.options?.length) return undefined;

  return setting.options.map((option) => ({
    value: String(option.optionValue?.value ?? option.itemId ?? option.name ?? ""),
    description: cleanText(option.displayName ?? option.name, 400) || undefined,
  }));
};

const extractDefault = (setting: WindowsSetting) => {
  const direct = setting.defaultValue;

  if (direct?.value !== undefined) return direct.value;

  if (setting.defaultOptionId && setting.options) {
    const option = setting.options.find(
      (candidate) => candidate.itemId === setting.defaultOptionId,
    );

    if (option) return option.optionValue?.value ?? option.displayName;
  }

  return undefined;
};

const omaUri = (setting: WindowsSetting): string =>
  `${setting.baseUri ?? ""}${setting.offsetUri ?? ""}`;

/** Best-effort Learn documentation link for a native CSP or Policy node. */
const learnUrl = (address: string): string | undefined => {
  const policy = address.match(/Vendor\/MSFT\/Policy\/Config\/([^/~]+)/);

  if (policy) {
    return `https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-${policy[1].toLowerCase()}`;
  }

  const csp = address.match(/Vendor\/MSFT\/([A-Za-z0-9]+)/);

  if (csp) {
    return `https://learn.microsoft.com/en-us/windows/client-management/mdm/${csp[1].toLowerCase()}-csp`;
  }

  return undefined;
};

const toProperty = (setting: WindowsSetting): Property | undefined => {
  const address = omaUri(setting);

  if (!address) return undefined;

  const type = mapType(setting);
  const min = setting.valueDefinition?.minimumValue ?? undefined;
  const max = setting.valueDefinition?.maximumValue ?? undefined;
  const cspVersion = setting.applicability?.configurationServiceProviderVersion;
  const minBuild = setting.applicability?.minimumSupportedVersion;

  return {
    key: setting.name ?? setting.id ?? address.split("/").pop() ?? address,
    name: cleanText(setting.displayName, 300) || setting.name || address,
    type,
    description: cleanText(setting.description, 1500),
    defaultValue: extractDefault(setting),
    enum: enumValues(setting),
    address,
    scope: /\/User\//i.test(address) ? "user" : "device",
    minOs: minBuild ? `${minBuild}+` : undefined,
    introducedIn: cspVersion ? `CSP ${cspVersion}` : undefined,
    min,
    max,
    source: setting.infoUrls?.[0] ?? learnUrl(address),
  };
};

const categoryName = (categoryById: Map<string, WindowsCategory>, id: string | undefined): string =>
  (id && categoryById.get(id)?.displayName) || "Uncategorised";

const rootName = (categoryById: Map<string, WindowsCategory>, id: string | undefined): string => {
  const category = id ? categoryById.get(id) : undefined;

  return categoryName(categoryById, category?.rootCategoryId ?? id);
};

export const loadWindows = async (): Promise<Collection[]> => {
  const [settingsRaw, categoriesRaw] = await Promise.all([
    fetchJson(`${RELEASE}/settings.json`, "windows/settings.json"),
    fetchJson(`${RELEASE}/categories.json`, "windows/categories.json"),
  ]);

  const { settings, categories } = parseWindowsCatalog(settingsRaw, categoriesRaw);

  const categoryById = new Map(categories.map((category) => [category.id, category]));
  const grouped = new Map<string, WindowsGroup>();

  for (const setting of settings) {
    if (setting.applicability?.platform !== "windows10") continue;

    if (!(setting.baseUri ?? "").startsWith("./")) continue;

    const property = toProperty(setting);

    if (!property) continue;

    const categoryId = setting.categoryId ?? "";
    const name = categoryName(categoryById, categoryId);
    let group = grouped.get(name);

    if (!group) {
      group = { name, root: rootName(categoryById, categoryId), properties: [] };
      grouped.set(name, group);
    }

    group.properties.push(property);
  }

  const used = new Set<string>();
  const collections: Collection[] = [];

  for (const group of grouped.values()) {
    const properties = group.properties.sort((a, b) => a.name.localeCompare(b.name));
    let identifier = slugify(group.name) || "settings";

    while (used.has(identifier)) identifier = `${identifier}-x`;

    used.add(identifier);

    collections.push({
      id: `windows/settings/${identifier}`,
      platform: "windows",
      kind: "csp",
      surface: "settings",
      identifier,
      name: group.name,
      description: `Windows MDM settings in the ${group.name} category, applied as OMA-URI (SyncML) values.`,
      group: group.root === group.name ? undefined : group.root,
      properties,
      source:
        "https://learn.microsoft.com/en-us/windows/client-management/mdm/configuration-service-provider-reference",
    });
  }

  collections.sort((a, b) => a.name.localeCompare(b.name));

  return collections;
};
