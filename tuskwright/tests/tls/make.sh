#!/usr/bin/env bash
# Makes the certificates that the tests in src/conn.rs give their server, good for 100 years.
# The keys are for these tests only: they guard nothing.
set -euo pipefail
cd "$(dirname "$0")"
trap 'rm -f ca.key ./*.csr ./*.srl ./*.ext' EXIT
request() { openssl req -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes "$@" 2>/dev/null; }
sign() { openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 36500 -out "$@" 2>/dev/null; }

# An authority of its own, as Amazon RDS has, and a server's request to it.
request -x509 -days 36500 -keyout ca.key -out ca.pem -subj "/CN=Test authority"
request -keyout server.key -out server.csr -subj "/CN=localhost"
openssl ecparam -name prime256v1 -genkey -noout | openssl pkcs8 -topk8 -nocrypt -out other.key

echo "subjectAltName=DNS:localhost" > signed.ext && sign signed.pem -extfile signed.ext
echo "subjectAltName=DNS:db.example.com" > elsewhere.ext && sign elsewhere.pem -extfile elsewhere.ext
# What the PostgreSQL manual has you make: a certificate signed by your own authority, which is
# version 1 with OpenSSL 3.0, and a self-signed one without a subjectAltName.
sign version1.pem
openssl x509 -in version1.pem -noout -text | grep -q "Version: 1 "
openssl req -x509 -days 36500 -key server.key -out self-signed.pem -subj "/CN=localhost"
