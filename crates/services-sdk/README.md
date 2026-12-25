# mttx-services-sdk

The connection between a Mattrax server and Mattrax Cloud Services
(`plans/services/README.md`): the WebSocket message types and codec, the
server key (ML-DSA-65) and its handshake signature, and the sans-IO
connection machine the server's shell drives.

`fixtures/` holds the wire contract. `tests/fixtures.rs` checks that every
fixture deserializes and serializes back to the same JSON, that `auth.json`
is the `connect.json` key signing `challenge.json`'s nonce. The landing tests
parse the same files.
