//! Cloud Services and the server's connection to it. Checked at every dashboard:
//! it asks a server key about an account only if Cloud Services issued that
//! account an ID token for that key, so a key announcing the world's origin is
//! never asked about accounts that only signed in to the world's server. Checked
//! after every step: a delivered purge leaves its
//! tenant with no live subscription; a hosted tenant never has more active devices
//! than the allowance in force when they were admitted, so it passes its free
//! devices only while an unlimited (subscribed) allowance is valid, and when Cloud
//! Services is unreachable after its allowance expired it is held to its free
//! devices. Checked after healing: a connected server answers every account's
//! access as its active configurations say, and every tenant's allowance is Cloud
//! Services'.
