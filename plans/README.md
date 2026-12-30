# Plans

Each plan turns one feature, usually from a GitHub issue, into a design that can be implemented: what changes, how it works, how it handles edge cases, and how it fits the rest of Mattrax. A plan names the crates and types involved and the properties that prove the result.

Plans build on each other. When a later plan needs something from an earlier one, the earlier plan leaves room for it instead of solving it early.

## Order

Core system design first, then items that are cheap but valuable.

| # | Plan | Issues | Status |
| --- | --- | --- | --- |
| 1 | [Groups and policy targeting](groups.md) | #580, #574 (partly), docs/policies "Who gets a policy" | Draft |
| 2 | Device users and user-scoped policies | — | Not started |
| 3 | Directory: claims from sign-ins, then SCIM | #1118 | Not started |
| 4 | Device state: desired, reported, queued, applied deployment | #1166 | Not started |
| 5 | Tenant creation and recovery with creator keys | #1180, #1181, #1183, #1187 | Not started |
| 6 | Per-tenant SAML SP entity ID and ACS URL | #1186 | Not started |
| — | Setting conflicts across policies | #1149 | Open question, see [groups.md](groups.md#open-questions) |
