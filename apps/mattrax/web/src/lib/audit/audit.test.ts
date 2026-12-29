import {
  array,
  assert,
  constantFrom,
  emailAddress,
  integer,
  nat,
  oneof,
  property,
  record,
  string,
} from "fast-check";
import { describe, expect, it } from "vite-plus/test";
import type { AuditEvent } from "~/lib/api/api";
import {
  actorView,
  appendTerm,
  applySuggestion,
  indexAtByte,
  failureMessage,
  filterActions,
  filterTerm,
  issueParts,
  issueSpan,
  mergeEvents,
  outcomeView,
  quoteValue,
  relativeTime,
} from "~/lib/audit/audit";

const NOW = 1_800_000_000_000;

const event = (id: string, at: number, overrides: object = {}): AuditEvent => ({
  id,
  at: new Date(at).toISOString(),
  tenant: "tnt_01J00000000000000000000000",
  summary: "summary",
  origin: null,
  outcome: { type: "success" },
  actor: { type: "system", task: "purge" },
  kind: "tenant.restored",
  data: {},
  ...overrides,
});

const utf8 = (text: string) => new TextEncoder().encode(text).length;

const arbEvent = record({ id: integer({ min: 0, max: 12 }), at: integer({ min: 0, max: 30 }) }).map(
  ({ id, at }) => event(`aud_${id}`, at * 1000),
);
const arbEvents = array(arbEvent, { maxLength: 20 });

const queryText = array(
  oneof(string({ unit: "binary" }), constantFrom("k", ":", " ", "(", ")", "é", "🙂", "𝔸")),
  { maxLength: 12 },
).map((pieces) => pieces.join(""));

const splitsPair = (text: string, index: number) =>
  index > 0 &&
  index < text.length &&
  /^[\uD800-\uDBFF][\uDC00-\uDFFF]$/.test(text.slice(index - 1, index + 1));

describe("indexAtByte", () => {
  it("maps the byte offset of every character boundary to its UTF-16 index", async () => {
    await assert(
      property(queryText, (query) => {
        let bytes = 0;
        let index = 0;
        for (const char of query) {
          if (indexAtByte(query, bytes) !== index) return false;
          bytes += utf8(char);
          index += char.length;
        }
        return indexAtByte(query, bytes) === index && index === query.length;
      }),
    );
  });

  it("never moves backwards, and stops at the end of the query", async () => {
    await assert(
      property(queryText, nat(), nat(), (query, a, b) => {
        const [low, high] = a <= b ? [a, b] : [b, a];
        return (
          indexAtByte(query, low) <= indexAtByte(query, high) &&
          indexAtByte(query, utf8(query) + high) === query.length
        );
      }),
    );
  });

  it("counts a character outside the BMP as two UTF-16 units", () => {
    expect(indexAtByte("🙂 knd:x", 5)).toBe(3);
  });
});

describe("issueSpan", () => {
  it("cuts the query into before, the bad span and after without losing text or splitting a character", async () => {
    await assert(
      property(queryText, nat(), (query, position) => {
        const issue = { message: "m", position };
        const { start, end } = issueSpan(query, issue);
        const parts = issueParts(query, issue);
        return (
          start <= end &&
          end <= query.length &&
          parts.before + parts.bad + parts.after === query &&
          Array.from(parts.before).length === parts.column &&
          !splitsPair(query, start) &&
          !splitsPair(query, end)
        );
      }),
    );
  });

  it("points at the value of a known key and at the key of an unknown one", () => {
    expect(issueParts("kind:device.sycn", { message: "m", position: 0 }).bad).toBe("device.sycn");
    expect(issueParts("knd:x", { message: "m", position: 0 }).bad).toBe("knd");
    expect(issueParts("🙂 kind:device.sycn", { message: "m", position: 5 }).bad).toBe(
      "device.sycn",
    );
  });

  it("points at the whole term when there is no value to point at", () => {
    expect(issueParts("kind: x", { message: "m", position: 0 }).bad).toBe("kind:");
    expect(issueParts("a (b", { message: "m", position: 2 }).bad).toBe("(");
  });
});

describe("applySuggestion", () => {
  it("replaces only the offending span", async () => {
    await assert(
      property(queryText, nat(), string({ minLength: 1 }), (query, position, suggestion) => {
        const issue = { message: "m", position, suggestion };
        const parts = issueParts(query, issue);
        const next = applySuggestion(query, issue) ?? "";
        return next.startsWith(parts.before) && next.endsWith(parts.after);
      }),
    );
  });

  it("changes nothing when the suggestion is the text already there", async () => {
    await assert(
      property(queryText, nat(), (query, position) => {
        const parts = issueParts(query, { message: "m", position });
        return applySuggestion(query, { message: "m", position, suggestion: parts.bad }) === query;
      }),
    );
  });

  it("fixes a misspelt key or kind and keeps the rest of the query", () => {
    expect(
      applySuggestion("knd:x outcome:failure", { message: "m", position: 0, suggestion: "kind" }),
    ).toBe("kind:x outcome:failure");
    expect(
      applySuggestion("kind:device.sycn", { message: "m", position: 0, suggestion: "device.sync" }),
    ).toBe("kind:device.sync");
    expect(
      applySuggestion("after:-24h knd:x", { message: "m", position: 11, suggestion: "kind" }),
    ).toBe("after:-24h kind:x");
  });

  it("does nothing without a suggestion", () => {
    expect(applySuggestion("kind:x", { message: "m", position: 0 })).toBeUndefined();
  });
});

describe("appendTerm", () => {
  it("adds a term once, however often it is applied", async () => {
    await assert(
      property(string(), string(), (query, value) => {
        const term = filterTerm("device", value);
        const once = appendTerm(query, term);
        return appendTerm(once, term) === once && ` ${once} `.includes(` ${term} `);
      }),
    );
  });
});

describe("quoteValue", () => {
  it("leaves plain values alone and quotes values the parser would split", () => {
    expect(quoteValue("dev_01J")).toBe("dev_01J");
    expect(quoteValue("a b")).toBe('"a b"');
    expect(quoteValue("(x)")).toBe('"(x)"');
    expect(quoteValue('x"y')).toBe(String.raw`"x\"y"`);
  });
});

describe("mergeEvents", () => {
  it("keeps one event per id, newest first, and drops no id", async () => {
    await assert(
      property(arbEvents, arbEvents, (current, incoming) => {
        const merged = mergeEvents(current, incoming);
        const ids = merged.map((e) => e.id);
        const wanted = new Set([...current, ...incoming].map((e) => e.id));
        const newestFirst = merged.every(
          (e, i) => i === 0 || Date.parse(merged[i - 1].at) >= Date.parse(e.at),
        );
        return new Set(ids).size === ids.length && ids.length === wanted.size && newestFirst;
      }),
    );
  });

  it("is unchanged when the same events arrive again", async () => {
    await assert(
      property(arbEvents, arbEvents, (current, incoming) => {
        const merged = mergeEvents(current, incoming);
        return JSON.stringify(mergeEvents(merged, incoming)) === JSON.stringify(merged);
      }),
    );
  });
});

describe("relativeTime", () => {
  it("says just now for anything under a minute, including clock skew", async () => {
    await assert(
      property(
        integer({ min: -3_600_000, max: 59_999 }),
        (elapsed) => relativeTime(new Date(NOW - elapsed).toISOString(), NOW) === "just now",
      ),
    );
  });

  it("counts minutes and hours within a day", async () => {
    await assert(
      property(integer({ min: 60_000, max: 86_399_999 }), (elapsed) =>
        /^\d+[mh] ago$/.test(relativeTime(new Date(NOW - elapsed).toISOString(), NOW)),
      ),
    );
  });
});

describe("failureMessage", () => {
  it("always has something to show", async () => {
    await assert(property(string(), (data) => failureMessage(data).length > 0));
  });

  it("prefers the problem's detail, then its title", () => {
    expect(
      failureMessage(
        JSON.stringify({ code: "not-allowed", detail: "This token matches no entry." }),
      ),
    ).toBe("This token matches no entry.");
    expect(failureMessage(JSON.stringify({ code: "session-revoked", title: "Unauthorized" }))).toBe(
      "Unauthorized",
    );
  });
});

describe("actorView", () => {
  it("names an identity by its email, or by its subject without one", async () => {
    await assert(
      property(emailAddress(), string({ minLength: 1 }), (email, subject) => {
        const withEmail = actorView({
          type: "identity",
          email,
          subject,
          provider: "mattrax",
          credential: "cookie",
          session: null,
        });
        const withoutEmail = actorView({
          type: "identity",
          email: null,
          subject,
          provider: "mattrax",
          credential: "dpop",
          session: null,
        });
        return (
          withEmail.title === email &&
          withEmail.icon === "browser" &&
          withoutEmail.title === subject &&
          withoutEmail.icon === "token"
        );
      }),
    );
  });
});

describe("outcomeView", () => {
  it("shows the code and the message of a failure", () => {
    expect(
      outcomeView({ type: "failure", code: "MDMErrorDomain 12021", message: "Not supported" }),
    ).toMatchObject({
      tone: "failure",
      detail: "MDMErrorDomain 12021: Not supported",
    });
  });
});

describe("filterActions", () => {
  it("offers the device, the actor and the kind of a device sync", () => {
    const sync = event("aud_1", NOW, {
      kind: "device.sync",
      data: { device: "dev_1", platform: "apple", applied: 1, facts: [], failures: [] },
      actor: {
        type: "identity",
        email: "a@acme.com",
        subject: "sub",
        provider: "mattrax",
        credential: "cookie",
        session: null,
      },
    });
    expect(filterActions(sync).map((action) => action.term)).toEqual([
      "device:dev_1",
      "actor:a@acme.com",
      "kind:device.sync",
    ]);
  });
});
