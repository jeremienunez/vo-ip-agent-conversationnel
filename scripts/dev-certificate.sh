#!/usr/bin/env bash
# Create a self-signed certificate for the development, in config/tls.
# The phones must be told to trust it. In production, use a real one.
#
#   ./scripts/dev-certificate.sh voip.local 192.168.1.10
set -euo pipefail
cd "$(dirname "$0")/.."

domain=${1:-voip.local}
address=${2:-127.0.0.1}
if [ -e config/tls/key.pem ]; then
  echo "config/tls/key.pem already exists: remove it first" >&2
  exit 1
fi
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 365 \
  -subj "/CN=$domain" -addext "subjectAltName=DNS:$domain,IP:$address" \
  -keyout config/tls/key.pem -out config/tls/certificate.pem 2>/dev/null
# The service runs under another account in its container.
chmod 644 config/tls/key.pem
echo "config/tls/certificate.pem is valid for $domain and $address, one year"
