# mttx-services-sdk

The connection between a Mattrax server and Mattrax Cloud Services: the
WebSocket message types and frames, and the server key (ML-DSA-65) that signs
the connection upgrade.

`fixtures/` holds the wire contract. `tests/fixtures.rs` checks that every
fixture deserializes and serializes back to the same JSON, and that
`connect.json` is its seed signing the upgrade. The landing tests parse the
same files.
