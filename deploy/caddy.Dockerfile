# Caddy с модулем DuckDNS для DNS-01 challenge.
# Порты 80 и 443 не нужны для проверки домена: сертификат выдаётся по TXT-записи.
FROM caddy:2-builder AS builder
RUN xcaddy build --with github.com/caddy-dns/duckdns

FROM caddy:2
COPY --from=builder /usr/bin/caddy /usr/bin/caddy
