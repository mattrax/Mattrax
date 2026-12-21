/**
 * Apple MDM vendor signing for Apple Push certificate requests.
 *
 * Apple only issues an MDM push certificate for a CSR that an MDM vendor has
 * signed. The vendor signs the tenant's CSR DER with its private key
 * (PKCS#1 v1.5, SHA-256) and wraps the CSR, signature and vendor certificate
 * chain in a plist that the tenant uploads to Apple's Push Certificates Portal.
 *
 * The vendor certificate itself is issued by Apple for a CSR we build from the
 * KMS key, and is checked here before it goes live.
 */
import {
  bitString,
  DerError,
  encode,
  encodeBitString,
  encodeNull,
  encodeOid,
  encodeSequence,
  encodeSet,
  encodeUtf8,
  expectUniversal,
  oid,
  parseExact,
  sequence,
  TAG_INTEGER,
  type Tlv,
  unsignedInteger,
} from "./der";
import {
  bytesEqual,
  type Certificate,
  isCa,
  issuedBy,
  OID_COMMON_NAME,
  parseCertificate,
  spkiKeyBits,
} from "./x509";

export const MIN_RSA_BITS = 2048;
export const MAX_CSR_DER_BYTES = 16 * 1024;

const RSA_ENCRYPTION_OID = "1.2.840.113549.1.1.1";

/** RSA PKCS#1 v1.5 signature algorithms a CSR may be signed with. */
const CSR_SIGNATURE_HASHES: Record<string, string> = {
  "1.2.840.113549.1.1.5": "SHA-1",
  "1.2.840.113549.1.1.11": "SHA-256",
  "1.2.840.113549.1.1.12": "SHA-384",
  "1.2.840.113549.1.1.13": "SHA-512",
};

/** Apple Worldwide Developer Relations intermediates that may issue the vendor certificate. */
const APPLE_WWDR_PEMS = [
  // G3, G4 and G5 are RSA and chain to Apple Root CA.
  `-----BEGIN CERTIFICATE-----
MIIEUTCCAzmgAwIBAgIQfK9pCiW3Of57m0R6wXjF7jANBgkqhkiG9w0BAQsFADBi
MQswCQYDVQQGEwJVUzETMBEGA1UEChMKQXBwbGUgSW5jLjEmMCQGA1UECxMdQXBw
bGUgQ2VydGlmaWNhdGlvbiBBdXRob3JpdHkxFjAUBgNVBAMTDUFwcGxlIFJvb3Qg
Q0EwHhcNMjAwMjE5MTgxMzQ3WhcNMzAwMjIwMDAwMDAwWjB1MUQwQgYDVQQDDDtB
cHBsZSBXb3JsZHdpZGUgRGV2ZWxvcGVyIFJlbGF0aW9ucyBDZXJ0aWZpY2F0aW9u
IEF1dGhvcml0eTELMAkGA1UECwwCRzMxEzARBgNVBAoMCkFwcGxlIEluYy4xCzAJ
BgNVBAYTAlVTMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA2PWJ/KhZ
C4fHTJEuLVaQ03gdpDDppUjvC0O/LYT7JF1FG+XrWTYSXFRknmxiLbTGl8rMPPbW
BpH85QKmHGq0edVny6zpPwcR4YS8Rx1mjjmi6LRJ7TrS4RBgeo6TjMrA2gzAg9Dj
+ZHWp4zIwXPirkbRYp2SqJBgN31ols2N4Pyb+ni743uvLRfdW/6AWSN1F7gSwe0b
5TTO/iK1nkmw5VW/j4SiPKi6xYaVFuQAyZ8D0MyzOhZ71gVcnetHrg21LYwOaU1A
0EtMOwSejSGxrC5DVDDOwYqGlJhL32oNP/77HK6XF8J4CjDgXx9UO0m3JQAaN4LS
VpelUkl8YDib7wIDAQABo4HvMIHsMBIGA1UdEwEB/wQIMAYBAf8CAQAwHwYDVR0j
BBgwFoAUK9BpR5R2Cf70a40uQKb3R01/CF4wRAYIKwYBBQUHAQEEODA2MDQGCCsG
AQUFBzABhihodHRwOi8vb2NzcC5hcHBsZS5jb20vb2NzcDAzLWFwcGxlcm9vdGNh
MC4GA1UdHwQnMCUwI6AhoB+GHWh0dHA6Ly9jcmwuYXBwbGUuY29tL3Jvb3QuY3Js
MB0GA1UdDgQWBBQJ/sAVkPmvZAqSErkmKGMMl+ynsjAOBgNVHQ8BAf8EBAMCAQYw
EAYKKoZIhvdjZAYCAQQCBQAwDQYJKoZIhvcNAQELBQADggEBAK1lE+j24IF3RAJH
Qr5fpTkg6mKp/cWQyXMT1Z6b0KoPjY3L7QHPbChAW8dVJEH4/M/BtSPp3Ozxb8qA
HXfCxGFJJWevD8o5Ja3T43rMMygNDi6hV0Bz+uZcrgZRKe3jhQxPYdwyFot30ETK
XXIDMUacrptAGvr04NM++i+MZp+XxFRZ79JI9AeZSWBZGcfdlNHAwWx/eCHvDOs7
bJmCS1JgOLU5gm3sUjFTvg+RTElJdI+mUcuER04ddSduvfnSXPN/wmwLCTbiZOTC
NwMUGdXqapSqqdv+9poIZ4vvK7iqF0mDr8/LvOnP6pVxsLRFoszlh6oKw0E6eVza
UDSdlTs=
-----END CERTIFICATE-----`,
  `-----BEGIN CERTIFICATE-----
MIIEVTCCAz2gAwIBAgIUE9x3lVJx5T3GMujM/+Uh88zFztIwDQYJKoZIhvcNAQEL
BQAwYjELMAkGA1UEBhMCVVMxEzARBgNVBAoTCkFwcGxlIEluYy4xJjAkBgNVBAsT
HUFwcGxlIENlcnRpZmljYXRpb24gQXV0aG9yaXR5MRYwFAYDVQQDEw1BcHBsZSBS
b290IENBMB4XDTIwMTIxNjE5MzYwNFoXDTMwMTIxMDAwMDAwMFowdTFEMEIGA1UE
Aww7QXBwbGUgV29ybGR3aWRlIERldmVsb3BlciBSZWxhdGlvbnMgQ2VydGlmaWNh
dGlvbiBBdXRob3JpdHkxCzAJBgNVBAsMAkc0MRMwEQYDVQQKDApBcHBsZSBJbmMu
MQswCQYDVQQGEwJVUzCCASIwDQYJKoZIhvcNAQEBBQADggEPADCCAQoCggEBANAf
eKp6JzKwRl/nF3bYoJ0OKY6tPTKlxGs3yeRBkWq3eXFdDDQEYHX3rkOPR8SGHgjo
v9Y5Ui8eZ/xx8YJtPH4GUnadLLzVQ+mxtLxAOnhRXVGhJeG+bJGdayFZGEHVD41t
QSo5SiHgkJ9OE0/QjJoyuNdqkh4laqQyziIZhQVg3AJK8lrrd3kCfcCXVGySjnYB
5kaP5eYq+6KwrRitbTOFOCOL6oqW7Z+uZk+jDEAnbZXQYojZQykn/e2kv1MukBVl
PNkuYmQzHWxq3Y4hqqRfFcYw7V/mjDaSlLfcOQIA+2SM1AyB8j/VNJeHdSbCb64D
YyEMe9QbsWLFApy9/a8CAwEAAaOB7zCB7DASBgNVHRMBAf8ECDAGAQH/AgEAMB8G
A1UdIwQYMBaAFCvQaUeUdgn+9GuNLkCm90dNfwheMEQGCCsGAQUFBwEBBDgwNjA0
BggrBgEFBQcwAYYoaHR0cDovL29jc3AuYXBwbGUuY29tL29jc3AwMy1hcHBsZXJv
b3RjYTAuBgNVHR8EJzAlMCOgIaAfhh1odHRwOi8vY3JsLmFwcGxlLmNvbS9yb290
LmNybDAdBgNVHQ4EFgQUW9n6HeeaGgujmXYiUIY+kchbd6gwDgYDVR0PAQH/BAQD
AgEGMBAGCiqGSIb3Y2QGAgEEAgUAMA0GCSqGSIb3DQEBCwUAA4IBAQA/Vj2e5bbD
eeZFIGi9v3OLLBKeAuOugCKMBB7DUshwgKj7zqew1UJEggOCTwb8O0kU+9h0UoWv
p50h5wESA5/NQFjQAde/MoMrU1goPO6cn1R2PWQnxn6NHThNLa6B5rmluJyJlPef
x4elUWY0GzlxOSTjh2fvpbFoe4zuPfeutnvi0v/fYcZqdUmVIkSoBPyUuAsuORFJ
EtHlgepZAE9bPFo22noicwkJac3AfOriJP6YRLj477JxPxpd1F1+M02cHSS+APCQ
A1iZQT0xWmJArzmoUUOSqwSonMJNsUvSq3xKX+udO7xPiEAGE/+QF4oIRynoYpgp
pU8RBWk6z/Kf
-----END CERTIFICATE-----`,
  `-----BEGIN CERTIFICATE-----
MIIEVTCCAz2gAwIBAgIUO36ACu7TAqHm7NuX2cqsKJzxaZQwDQYJKoZIhvcNAQEL
BQAwYjELMAkGA1UEBhMCVVMxEzARBgNVBAoTCkFwcGxlIEluYy4xJjAkBgNVBAsT
HUFwcGxlIENlcnRpZmljYXRpb24gQXV0aG9yaXR5MRYwFAYDVQQDEw1BcHBsZSBS
b290IENBMB4XDTIwMTIxNjE5Mzg1NloXDTMwMTIxMDAwMDAwMFowdTFEMEIGA1UE
Aww7QXBwbGUgV29ybGR3aWRlIERldmVsb3BlciBSZWxhdGlvbnMgQ2VydGlmaWNh
dGlvbiBBdXRob3JpdHkxCzAJBgNVBAsMAkc1MRMwEQYDVQQKDApBcHBsZSBJbmMu
MQswCQYDVQQGEwJVUzCCASIwDQYJKoZIhvcNAQEBBQADggEPADCCAQoCggEBAJ9d
2h/7+rzQSyI8x9Ym+hf39J8ePmQRZprvXr6rNL2qLCFu1h6UIYUsdMEOEGGqPGNK
fkrjyHXWz8KcCEh7arkpsclm/ciKFtGyBDyCuoBs4v8Kcuus/jtvSL6eixFNlX2y
e5AvAhxO/Em+12+1T754xtress3J2WYRO1rpCUVziVDUTuJoBX7adZxLAa7a489t
dE3eU9DVGjiCOtCd410pe7GB6iknC/tgfIYS+/BiTwbnTNEf2W2e7XPaeCENnXDZ
RleQX2eEwXN3CqhiYraucIa7dSOJrXn25qTU/YMmMgo7JJJbIKGc0S+AGJvdPAvn
tf3sgFcPF54/K4cnu/cCAwEAAaOB7zCB7DASBgNVHRMBAf8ECDAGAQH/AgEAMB8G
A1UdIwQYMBaAFCvQaUeUdgn+9GuNLkCm90dNfwheMEQGCCsGAQUFBwEBBDgwNjA0
BggrBgEFBQcwAYYoaHR0cDovL29jc3AuYXBwbGUuY29tL29jc3AwMy1hcHBsZXJv
b3RjYTAuBgNVHR8EJzAlMCOgIaAfhh1odHRwOi8vY3JsLmFwcGxlLmNvbS9yb290
LmNybDAdBgNVHQ4EFgQUGYuXjUpbYXhX9KVcNRKKOQjjsHUwDgYDVR0PAQH/BAQD
AgEGMBAGCiqGSIb3Y2QGAgEEAgUAMA0GCSqGSIb3DQEBCwUAA4IBAQBaxDWi2eYK
nlKiAIIid81yL5D5Iq8UJcyqCkJgksK9dR3rTMoV5X5rQBBe+1tFdA3wen2Ikc7e
Y4tCidIY30GzWJ4GCIdI3UCvI9Xt6yxg5eukfxzpnIPWlF9MYjmKTq4TjX1DuNxe
rL4YQPLmDyxdE5Pxe2WowmhI3v+0lpsM+zI2np4NlV84CouW0hJst4sLjtc+7G8B
qs5NRWDbhHFmYuUZZTDNiv9FU/tu+4h3Q8NIY/n3UbNyXnniVs+8u4S5OFp4rhFI
UrsNNYuU3sx0mmj1SWCUrPKosxWGkNDMMEOG0+VwAlG0gcCol9Tq6rCMCUDvOJOy
zSID62dDZchF
-----END CERTIFICATE-----`,
  // G6 is ECDSA P-384 and chains to Apple Root CA - G3.
  `-----BEGIN CERTIFICATE-----
MIIDFjCCApygAwIBAgIUIsGhRwp0c2nvU4YSycafPTjzbNcwCgYIKoZIzj0EAwMw
ZzEbMBkGA1UEAwwSQXBwbGUgUm9vdCBDQSAtIEczMSYwJAYDVQQLDB1BcHBsZSBD
ZXJ0aWZpY2F0aW9uIEF1dGhvcml0eTETMBEGA1UECgwKQXBwbGUgSW5jLjELMAkG
A1UEBhMCVVMwHhcNMjEwMzE3MjAzNzEwWhcNMzYwMzE5MDAwMDAwWjB1MUQwQgYD
VQQDDDtBcHBsZSBXb3JsZHdpZGUgRGV2ZWxvcGVyIFJlbGF0aW9ucyBDZXJ0aWZp
Y2F0aW9uIEF1dGhvcml0eTELMAkGA1UECwwCRzYxEzARBgNVBAoMCkFwcGxlIElu
Yy4xCzAJBgNVBAYTAlVTMHYwEAYHKoZIzj0CAQYFK4EEACIDYgAEbsQKC94PrlWm
ZXnXgtxzdVJL8T0SGYngDRGpngn3N6PT8JMEb7FDi4bBmPhCnZ3/sq6PF/cGcKXW
sL5vOteRhyJ45x3ASP7cOB+aao90fcpxSv/EZFbniAbNgZGhIhpIo4H6MIH3MBIG
A1UdEwEB/wQIMAYBAf8CAQAwHwYDVR0jBBgwFoAUu7DeoVgziJqkipnevr3rr9rL
JKswRgYIKwYBBQUHAQEEOjA4MDYGCCsGAQUFBzABhipodHRwOi8vb2NzcC5hcHBs
ZS5jb20vb2NzcDAzLWFwcGxlcm9vdGNhZzMwNwYDVR0fBDAwLjAsoCqgKIYmaHR0
cDovL2NybC5hcHBsZS5jb20vYXBwbGVyb290Y2FnMy5jcmwwHQYDVR0OBBYEFD8v
lCNR01DJmig97bB85c+lkGKZMA4GA1UdDwEB/wQEAwIBBjAQBgoqhkiG92NkBgIB
BAIFADAKBggqhkjOPQQDAwNoADBlAjBAXhSq5IyKogMCPtw490BaB677CaEGJXuf
QB/EqZGd6CSjiCtOnuMTbXVXmxxcxfkCMQDTSPxarZXvNrkxU3TkUMI33yzvFVVR
T4wxWJC994OsdcZ4+RGNsYDyR5gmdr0nDGg=
-----END CERTIFICATE-----`,
];

const APPLE_ROOT_PEMS = [
  // Apple Root CA
  `-----BEGIN CERTIFICATE-----
MIIEuzCCA6OgAwIBAgIBAjANBgkqhkiG9w0BAQUFADBiMQswCQYDVQQGEwJVUzET
MBEGA1UEChMKQXBwbGUgSW5jLjEmMCQGA1UECxMdQXBwbGUgQ2VydGlmaWNhdGlv
biBBdXRob3JpdHkxFjAUBgNVBAMTDUFwcGxlIFJvb3QgQ0EwHhcNMDYwNDI1MjE0
MDM2WhcNMzUwMjA5MjE0MDM2WjBiMQswCQYDVQQGEwJVUzETMBEGA1UEChMKQXBw
bGUgSW5jLjEmMCQGA1UECxMdQXBwbGUgQ2VydGlmaWNhdGlvbiBBdXRob3JpdHkx
FjAUBgNVBAMTDUFwcGxlIFJvb3QgQ0EwggEiMA0GCSqGSIb3DQEBAQUAA4IBDwAw
ggEKAoIBAQDkkakJH5HbHkdQ6wXtXnmELes2oldMVeyLGYne+Uts9QerIjAC6Bg+
+FAJ039BqJj50cpmnCRrEdCju+QbKsMflZ56DKRHi1vUFjczy8QPTc4UadHJGXL1
XQ7Vf1+b8iUDulWPTV0N8WQ1IxVLFVkds5T39pyez1C6wVhQZ48ItCD3y6wsIG9w
tj8BMIy3Q88PnT3zK0koGsj+zrW5DtleHNbLPbU6rfQPDgCSC7EhFi501TwN22IW
q6NxkkdTVcGvL0Gz+PvjcM3mo0xFfh9Ma1CWQYnEdGILEINBhzOKgbEwWOxaBDKM
aLOPHd5lc/9nXmW8Sdh2nzMUZaF3lMktAgMBAAGjggF6MIIBdjAOBgNVHQ8BAf8E
BAMCAQYwDwYDVR0TAQH/BAUwAwEB/zAdBgNVHQ4EFgQUK9BpR5R2Cf70a40uQKb3
R01/CF4wHwYDVR0jBBgwFoAUK9BpR5R2Cf70a40uQKb3R01/CF4wggERBgNVHSAE
ggEIMIIBBDCCAQAGCSqGSIb3Y2QFATCB8jAqBggrBgEFBQcCARYeaHR0cHM6Ly93
d3cuYXBwbGUuY29tL2FwcGxlY2EvMIHDBggrBgEFBQcCAjCBthqBs1JlbGlhbmNl
IG9uIHRoaXMgY2VydGlmaWNhdGUgYnkgYW55IHBhcnR5IGFzc3VtZXMgYWNjZXB0
YW5jZSBvZiB0aGUgdGhlbiBhcHBsaWNhYmxlIHN0YW5kYXJkIHRlcm1zIGFuZCBj
b25kaXRpb25zIG9mIHVzZSwgY2VydGlmaWNhdGUgcG9saWN5IGFuZCBjZXJ0aWZp
Y2F0aW9uIHByYWN0aWNlIHN0YXRlbWVudHMuMA0GCSqGSIb3DQEBBQUAA4IBAQBc
NplMLXi37Yyb3PN3m/J20ncwT8EfhYOFG5k9RzfyqZtAjizUsZAS2L70c5vu0mQP
y3lPNNiiPvl4/2vIB+x9OYOLUyDTOMSxv5pPCmv/K/xZpwUJfBdAVhEedNO3iyM7
R6PVbyTi69G3cN8PReEnyvFteO3ntRcXqNx+IjXKJdXZD9Zr1KIkIxH3oayPc4Fg
xhtbCS+SsvhESPBgOJ4V9T0mZyCKM2r3DYLP3uujL/lTaltkwGMzd/c6ByxW69oP
IQ7aunMZT7XZNn/Bh1XZp5m5MkL72NVxnn6hUrcbvZNCJBIqxw8dtk2cXmPIS4AX
UKqK1drk/NAJBzewdXUh
-----END CERTIFICATE-----`,
  // Apple Root CA - G3
  `-----BEGIN CERTIFICATE-----
MIICQzCCAcmgAwIBAgIILcX8iNLFS5UwCgYIKoZIzj0EAwMwZzEbMBkGA1UEAwwS
QXBwbGUgUm9vdCBDQSAtIEczMSYwJAYDVQQLDB1BcHBsZSBDZXJ0aWZpY2F0aW9u
IEF1dGhvcml0eTETMBEGA1UECgwKQXBwbGUgSW5jLjELMAkGA1UEBhMCVVMwHhcN
MTQwNDMwMTgxOTA2WhcNMzkwNDMwMTgxOTA2WjBnMRswGQYDVQQDDBJBcHBsZSBS
b290IENBIC0gRzMxJjAkBgNVBAsMHUFwcGxlIENlcnRpZmljYXRpb24gQXV0aG9y
aXR5MRMwEQYDVQQKDApBcHBsZSBJbmMuMQswCQYDVQQGEwJVUzB2MBAGByqGSM49
AgEGBSuBBAAiA2IABJjpLz1AcqTtkyJygRMc3RCV8cWjTnHcFBbZDuWmBSp3ZHtf
TjjTuxxEtX/1H7YyYl3J6YRbTzBPEVoA/VhYDKX1DyxNB0cTddqXl5dvMVztK517
IDvYuVTZXpmkOlEKMaNCMEAwHQYDVR0OBBYEFLuw3qFYM4iapIqZ3r6966/ayySr
MA8GA1UdEwEB/wQFMAMBAf8wDgYDVR0PAQH/BAQDAgEGMAoGCCqGSM49BAMDA2gA
MGUCMQCD6cHEFl4aXTQY2e3v9GwOAEZLuN+yRhHFD/3meoyhpmvOwgPUnPWTxnS4
at+qIxUCMG1mihDK1A3UT82NQz60imOlM27jbdoXt2QfyFMm+YhidDkLF1vLUagM
6BgD56KyKA==
-----END CERTIFICATE-----`,
];

export class InvalidCsr extends Error {}

/** Algorithm OID of an AlgorithmIdentifier. */
function algorithmOid(tlv: Tlv): string {
  const fields = sequence(tlv);
  if (fields.length < 1 || fields.length > 2) throw new DerError("invalid AlgorithmIdentifier");
  return oid(fields[0]!);
}

/** Bit length of the RSA modulus in a SubjectPublicKeyInfo. */
function rsaModulusBits(spki: Tlv): number {
  const fields = sequence(spki);
  if (fields.length !== 2) throw new DerError("invalid SubjectPublicKeyInfo");
  if (algorithmOid(fields[0]!) !== RSA_ENCRYPTION_OID) {
    throw new InvalidCsr("only RSA public keys are supported");
  }
  const key = sequence(parseExact(bitString(fields[1]!)));
  if (key.length !== 2) throw new DerError("invalid RSAPublicKey");
  const modulus = unsignedInteger(key[0]!);
  unsignedInteger(key[1]!);
  if (modulus.every((byte) => byte === 0)) throw new DerError("zero RSA modulus");
  return modulus.length * 8 - Math.clz32(modulus[0]!) + 24;
}

/**
 * Check that `csrDer` is a PKCS#10 CSR for an RSA key of at least
 * `minBits` bits whose self-signature verifies.
 */
export async function validateRsaCsr(csrDer: Uint8Array<ArrayBuffer>, minBits = MIN_RSA_BITS): Promise<void> {
  if (csrDer.length > MAX_CSR_DER_BYTES) throw new InvalidCsr("CSR exceeds 16 KiB");
  try {
    const parts = sequence(parseExact(csrDer));
    if (parts.length !== 3) throw new InvalidCsr("CertificationRequest must have three fields");
    const [info, signatureAlgorithm, signatureValue] = parts as [Tlv, Tlv, Tlv];
    const fields = sequence(info);
    if (fields.length < 3 || fields.length > 4) throw new InvalidCsr("invalid CertificationRequestInfo");
    const version = unsignedInteger(fields[0]!);
    if (version.length !== 1 || version[0] !== 0) throw new InvalidCsr("unsupported CSR version");
    expectUniversal(fields[1]!, 16, true);
    const spki = expectUniversal(fields[2]!, 16, true);
    const attributes = fields[3];
    if (attributes && (attributes.tagClass !== 2 || attributes.tagNumber !== 0 || !attributes.constructed)) {
      throw new InvalidCsr("invalid CSR attributes");
    }

    const bits = rsaModulusBits(spki);
    if (bits < minBits) throw new InvalidCsr(`RSA modulus is ${bits} bits, minimum is ${minBits}`);

    const hash = CSR_SIGNATURE_HASHES[algorithmOid(signatureAlgorithm)];
    if (!hash) throw new InvalidCsr("unsupported CSR signature algorithm");
    const publicKey = await crypto.subtle.importKey(
      "spki",
      spki.raw,
      { name: "RSASSA-PKCS1-v1_5", hash },
      false,
      ["verify"],
    );
    const valid = await crypto.subtle.verify("RSASSA-PKCS1-v1_5", publicKey, bitString(signatureValue), info.raw);
    if (!valid) throw new InvalidCsr("CSR signature does not verify");
  } catch (error) {
    if (error instanceof InvalidCsr) throw error;
    throw new InvalidCsr(error instanceof Error ? error.message : "invalid CSR");
  }
}

interface PemBlock {
  readonly label: string;
  readonly der: Uint8Array<ArrayBuffer>;
}

/** Decode every PEM block in `pem`. */
export function decodePem(pem: string): PemBlock[] {
  const blocks: PemBlock[] = [];
  const pattern = /-----BEGIN ([A-Z0-9 ]+)-----([\s\S]*?)-----END \1-----/g;
  for (const match of pem.matchAll(pattern)) {
    blocks.push({ label: match[1]!, der: base64ToBytes(match[2]!.replace(/\s+/g, "")) });
  }
  return blocks;
}

export function encodePem(label: string, der: Uint8Array<ArrayBuffer>): string {
  const lines = bytesToBase64(der).match(/.{1,64}/g) ?? [];
  return `-----BEGIN ${label}-----\n${lines.join("\n")}\n-----END ${label}-----`;
}

// --- Vendor CSR -------------------------------------------------------------

const SHA256_WITH_RSA_OID = "1.2.840.113549.1.1.11";
const ORGANIZATION_OID = "2.5.4.10";

/** The SubjectPublicKeyInfo DER in a PKCS#10 CSR. */
export function csrPublicKey(csrDer: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer> {
  const [info] = sequence(parseExact(csrDer));
  const spki = sequence(info!)[2];
  if (!spki) throw new DerError("CSR has no public key");
  return expectUniversal(spki, 16, true).raw;
}

/** The CertificationRequestInfo for the vendor key. Apple ignores the subject and names the certificate itself. */
export function vendorCsrInfo(spki: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer> {
  const attribute = (type: string, value: string) => encodeSet(encodeSequence(encodeOid(type), encodeUtf8(value)));
  return encodeSequence(
    encode(TAG_INTEGER, new Uint8Array([0])),
    encodeSequence(attribute(ORGANIZATION_OID, "Mattrax"), attribute(OID_COMMON_NAME, "Mattrax MDM Vendor")),
    spki,
    // Empty attributes, which PKCS#10 requires to be present.
    encode(0xa0, new Uint8Array()),
  );
}

/** Wrap a CertificationRequestInfo and its SHA-256 RSA signature into a CSR. */
export function assembleCsr(info: Uint8Array<ArrayBuffer>, signature: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer> {
  return encodeSequence(info, encodeSequence(encodeOid(SHA256_WITH_RSA_OID), encodeNull()), encodeBitString(signature));
}

// --- Vendor certificate ------------------------------------------------------

export interface TrustStore {
  readonly intermediates: readonly Certificate[];
  readonly roots: readonly Certificate[];
}

const certificateFromPem = (pem: string) => parseCertificate(decodePem(pem)[0]!.der);

/** The bundled Apple WWDR intermediates and roots. */
export const appleTrustStore = (): TrustStore => ({
  intermediates: APPLE_WWDR_PEMS.map(certificateFromPem),
  roots: APPLE_ROOT_PEMS.map(certificateFromPem),
});

/** Apple names vendor certificates "MDM Vendor: <company>". */
export const MDM_VENDOR_COMMON_NAME_PREFIX = "MDM Vendor:";

/**
 * The Apple extension that marks an MDM vendor certificate. It is not
 * documented and we have not seen a real certificate yet, so it is not
 * checked. Confirm it against the first real certificate (the upload logs
 * every Apple extension OID it sees) and set it here; the check then requires it.
 */
export const MDM_VENDOR_EXTENSION_OID: string | null = null;

const APPLE_OID_PREFIX = "1.2.840.113635.";

export class InvalidVendorCertificate extends Error {}

export interface VendorCertificateCheck {
  /** The pending CSR the certificate must be for. */
  readonly csrDer: Uint8Array<ArrayBuffer>;
  /** Expiry of the live certificate, if there is one. */
  readonly liveNotAfter: number | null;
  readonly teamId: string;
  readonly now: number;
  readonly trust: TrustStore;
}

export interface AcceptedVendorCertificate {
  readonly certificate: Certificate;
  /** The vendor certificate, its intermediate and root, as the plist carries them. */
  readonly chain: readonly Certificate[];
  /** Apple extension OIDs on the certificate, logged until the vendor OID is confirmed. */
  readonly appleExtensions: readonly string[];
}

/** The vendor certificate, the bundled intermediate that issued it and that intermediate's root. */
export async function appleChain(certificate: Certificate, trust: TrustStore, now: number): Promise<Certificate[] | null> {
  for (const intermediate of trust.intermediates) {
    if (intermediate.notAfter <= now || !(await issuedBy(certificate, intermediate))) continue;
    for (const root of trust.roots) {
      if (await issuedBy(intermediate, root)) return [certificate, intermediate, root];
    }
  }
  return null;
}

/** Check an uploaded vendor certificate before it goes live. Throws `InvalidVendorCertificate` with the reason. */
export async function checkVendorCertificate(
  der: Uint8Array<ArrayBuffer>,
  check: VendorCertificateCheck,
): Promise<AcceptedVendorCertificate> {
  const fail = (message: string) => new InvalidVendorCertificate(message);
  let certificate: Certificate;
  try {
    certificate = parseCertificate(der);
  } catch {
    throw fail("The file is not a DER or PEM X.509 certificate.");
  }
  if (isCa(certificate)) throw fail("The certificate is a CA certificate.");

  const chain = await appleChain(certificate, check.trust, check.now);
  if (!chain) throw fail("The certificate was not issued by an Apple Worldwide Developer Relations CA.");

  const commonName = certificate.subject.find((attribute) => attribute.type === OID_COMMON_NAME)?.value ?? "";
  if (!commonName.startsWith(MDM_VENDOR_COMMON_NAME_PREFIX)) {
    throw fail(`The certificate is not an MDM vendor certificate (its name is "${commonName}").`);
  }
  const appleExtensions = certificate.extensions.map((item) => item.oid).filter((item) => item.startsWith(APPLE_OID_PREFIX));
  if (MDM_VENDOR_EXTENSION_OID !== null && !appleExtensions.includes(MDM_VENDOR_EXTENSION_OID)) {
    throw fail("The certificate is missing Apple's MDM vendor extension.");
  }
  // The CSR is public, so another Apple team could get a certificate for our key.
  if (!certificate.subject.some((attribute) => attribute.value === check.teamId)) {
    throw fail(`The certificate does not belong to Apple team ${check.teamId}.`);
  }

  const certificateKey = spkiKeyBits(certificate.spki);
  const csrKey = spkiKeyBits(csrPublicKey(check.csrDer));
  if (certificateKey.algorithm !== csrKey.algorithm || !bytesEqual(certificateKey.key, csrKey.key)) {
    throw fail("The certificate is not for the pending CSR's key.");
  }

  if (certificate.notBefore > check.now) throw fail("The certificate is not valid yet.");
  if (certificate.notAfter <= check.now) throw fail("The certificate has expired.");
  if (check.liveNotAfter !== null && certificate.notAfter <= check.liveNotAfter) {
    throw fail("The certificate expires no later than the live one.");
  }
  return { certificate, chain, appleExtensions };
}

/** The certificate chain PEM the push CSR plist carries. */
export const chainPem = (chain: readonly Certificate[]) =>
  chain.map((certificate) => encodePem("CERTIFICATE", certificate.der)).join("\n");
function escapeXml(value: string): string {
  return value.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

/** The XML plist Apple expects for a vendor-signed push certificate request. */
export function pushCsrPlist(chainPem: string, csrDer: Uint8Array<ArrayBuffer>, signature: Uint8Array<ArrayBuffer>): string {
  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">',
    '<plist version="1.0">',
    "<dict>",
    "\t<key>PushCertCertificateChain</key>",
    `\t<string>${escapeXml(chainPem)}</string>`,
    "\t<key>PushCertRequestCSR</key>",
    `\t<data>${bytesToBase64(csrDer)}</data>`,
    "\t<key>PushCertSignature</key>",
    `\t<data>${bytesToBase64(signature)}</data>`,
    "</dict>",
    "</plist>",
    "",
  ].join("\n");
}

export function bytesToBase64(bytes: Uint8Array<ArrayBuffer>): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
}

/** Decode standard base64. Throws on invalid input. */
export function base64ToBytes(value: string): Uint8Array<ArrayBuffer> {
  const binary = atob(value);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
  return out;
}
