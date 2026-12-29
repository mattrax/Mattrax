# mttx-services-sdk

The connection between a Mattrax server and Mattrax Cloud Services: the
WebSocket message types and frames, and the server key (ML-DSA-65) whose
signature over the upgrade (public key, timestamp, nonce and Cloud Services'
origin) authenticates the connection.

The server sends `hello` (answered with whether it is hosted and the
secret it authenticates with as the Mattrax SSO client whose `client_id` is
its key ID), `usage` (answered with the tenant's device
allowance: `{}` for a self-hosted server, otherwise `allowed_devices`,
`free_devices` and `valid_until`), `purged` and `apns_sign`. Cloud Services
sends `access`. Unknown fields are ignored.

`fixtures/` holds the wire contract. `tests/fixtures.rs` checks that every
fixture deserializes and serializes back to the same JSON, and that
`connect.json` is its seed signing the upgrade. The landing tests parse the
same files.
