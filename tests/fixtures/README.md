# Local TLS test credentials

These three DER files are synthetic credentials generated for the loopback transport tests on 9 October 2026. They contain no xTool or user credentials. The private keys are intentionally public test data and must never be used outside tests.

`localhost-cert.der` (now in `simulator/certs/`, since the simulator ships it) is a self-signed EC certificate with subject/issuer CN=localhost, valid from 9 October 2026 21:37:38 UTC to 6 October 2036 21:37:38 UTC. `localhost-key.der` is its matching key. `localhost-wrong-key.der` is a different key used to prove that certificate pin matching alone cannot satisfy TLS handshake signature verification.

The fake server binds only to loopback. The exact-pin test policy does not use certificate date validation, so these fixed fixtures are not time-dependent trust-store certificates. No real device certificate is checked into this directory.

Generated with OpenSSL 3.5.5 using:

```sh
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 3650 -subj /CN=localhost -addext subjectAltName=DNS:localhost -keyout /tmp/lasercraft-test-key.pem -out /tmp/lasercraft-test-cert.pem
openssl x509 -in /tmp/lasercraft-test-cert.pem -outform DER -out localhost-cert.der
openssl pkcs8 -topk8 -nocrypt -in /tmp/lasercraft-test-key.pem -outform DER -out localhost-key.der
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out /tmp/lasercraft-wrong-key.pem
openssl pkcs8 -topk8 -nocrypt -in /tmp/lasercraft-wrong-key.pem -outform DER -out localhost-wrong-key.der
```

`material-http-leaf.der` and `material-http-key.der` are a synthetic localhost
TLS server certificate and PKCS#8 key for the material HTTP deadline test. The
certificate is signed by the existing localhost CA, has `CA:FALSE`, digital
signature key usage, server-auth extended usage and `DNS:localhost`. Unlike the
device exact-pin fixtures, this test uses normal chain, hostname and date
validation. Its usable period starts 26 October 2026 20:45:11 UTC and ends at
the CA expiry, 6 October 2036 21:37:38 UTC. Regenerate before that expiry.

The leaf was generated with an EC prime256v1 key and signed using OpenSSL
`x509 -req`, serial 73901, 3650 days, and the extensions above. These are public
test credentials, never device or service credentials.
