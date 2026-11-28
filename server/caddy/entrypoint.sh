#!/bin/sh
# Turn .env into what the Caddyfile reads, then start Caddy.
set -eu

if [ -n "${DOMAIN:-}" ]; then
	# Automatic HTTPS (Let's Encrypt / ZeroSSL) for this name; ports 80 and 443 must reach this host.
	KLANG_SITE="$DOMAIN"
else
	KLANG_SITE=":80"
fi
export KLANG_SITE

case "${KLANG_API_KEY:-}" in
	*[!A-Za-z0-9._~-]*)
		echo "KLANG_API_KEY may only contain letters, digits and . _ ~ - (try: openssl rand -hex 24)" >&2
		exit 1
		;;
esac
KLANG_BASIC="$(printf '%s:%s' "${KLANG_API_USER:-klang}" "${KLANG_API_KEY:-}" | base64 | tr -d '\n')"
export KLANG_BASIC

exec caddy run --config /etc/caddy/Caddyfile --adapter caddyfile
