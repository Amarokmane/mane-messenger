---
title: Эксплуатация
type: ops
status: draft
tags: [deploy, docker, backup, vps]
created: 2026-12-02
updated: 2026-12-02
---

# Эксплуатация

> Адреса в этом документе — примеры (`192.168.1.x`, `203.0.113.x`). Реальные значения хранятся в `.env` на сервере и в репозиторий не попадают.

Соответствует контракту v3.

Значения портов, переменных и путей — [[CONTRACT|Контракт]] v2, §2 и §13. Каждое утверждение проверяемо командой из текста.

## 1. Топология dev и prod

| | dev (эта машина) | prod (VPS) |
|---|---|---|
| ОС | Windows 11, Docker Desktop | Debian/Ubuntu, 2 ГБ RAM, 1 ядро, 25 ГБ SSD |
| Сервер | контейнер `mm`, порт `8081:8080` | бинарь `mm-server` под systemd |
| `MM_BIND` | `0.0.0.0:8080` | `127.0.0.1:8080` |
| Порт на хосте | `8081` | не публикуется, только loopback |
| TLS | нет, `http://localhost:8081` | на прокси: cloudflared или Caddy |
| `MM_PUBLIC_URL` | `http://localhost:8081` | `https://<домен>` |
| `MM_COOKIE_SECURE` | `false` | `true` |
| `MM_TRUST_PROXY` | `false` | `true` |
| `MM_LOG_FORMAT` | `pretty` | `json` |
| `MM_REGISTRATION` | `open` | `invite` или `closed` |
| CLI | `mm-cli` на машине администратора, сессия в `%APPDATA%` | то же, `MM_SERVER_URL` на прод |
| Фронтенд | Vite `5173`, `/api` проксируется на `8081` | собран в бандл, вшит в бинарь |
| Порт `8080` на хосте | занят `omni-tools`, не использовать | n/a |

На dev порты `80`/`443` не занимаются. На VPS рядом живёт 3x-ui: перед выбором портов — `ss -tulpn`.

Промежуточный этап — «prod на домашней машине»: тот же compose, но публикуется через роутер. Исходные данные этой машины:

| Параметр | Значение |
|---|---|
| Белый статический IP | `203.0.113.10` |
| Роутер | `192.168.1.1` |
| Сервер в LAN | `192.168.1.10` |
| Брандмауэр Windows | включён на всех профилях |
| VPN (HAPP) | выборочный, по приложениям и доменам; на входящие соединения не влияет |
| Порт приложения | `8081` на `127.0.0.1` (только локально и для CLI) |
| Наружу | `443` через Caddy |

## 2. `docker-compose.yml`

Корень репозитория. Запуск: `docker compose up -d --build`; проверка: `curl -fsS http://localhost:8081/readyz`.

```yaml
services:
  mm:
    build:
      context: .
      dockerfile: Dockerfile
    image: mm:1.0.9
    container_name: mm
    restart: unless-stopped
    ports:
      - "8081:8080"
    volumes:
      - ./data:/data
      - ./client/dist:/app/static:ro
    environment:
      MM_DB: /data/mm.db
      MM_BIND: 0.0.0.0:8080
      MM_PUBLIC_URL: ${MM_PUBLIC_URL:-http://localhost:8081}
      MM_INVITE: ${MM_INVITE:?MM_INVITE is required}
      MM_LOG: ${MM_LOG:-info}
      MM_LOG_FORMAT: ${MM_LOG_FORMAT:-pretty}
      MM_COOKIE_SECURE: ${MM_COOKIE_SECURE:-false}
      MM_TRUST_PROXY: ${MM_TRUST_PROXY:-false}
      MM_STATIC_DIR: /app/static
      MM_REGISTRATION: ${MM_REGISTRATION:-open}
      MM_SIGNUP_CODE: ${MM_SIGNUP_CODE:-}
    healthcheck:
      test: ["CMD", "/mm-server", "healthcheck"]
      interval: 30s
      timeout: 5s
      retries: 3
      start_period: 10s
    logging:
      driver: json-file
      options:
        max-size: "10m"
        max-file: "3"
```

Без `MM_INVITE` compose падает на подстановке: контракт §13 объявляет её обязательной, даже когда регистрация открыта и стартовый инвайт не используется.

`healthcheck` вызывает подкоманду `mm-server healthcheck`, которая делает `GET http://127.0.0.1:8080/readyz` (адрес — из `MM_BIND`) и возвращает код выхода. Контейнер считается нездоровым, если БД недоступна (`503`). В `scratch`-образе нет `curl`, поэтому самопроверка встроена в бинарь.

## 3. `Dockerfile`

```dockerfile
# ---------- 1. фронтенд ----------
FROM node:22-alpine AS web
WORKDIR /web
COPY client/package.json client/package-lock.json ./
RUN npm ci
COPY client/ ./
RUN npm run build                 # → /web/dist

# ---------- 2. сервер, статика вшивается rust-embed ----------
FROM rust:1-slim AS build
ENV CC_x86_64_unknown_linux_musl=musl-gcc \
    CARGO_TARGET_x86_64_UNKNOWN_LINUX_MUSL_LINKER=musl-gcc
RUN apt-get update \
 && apt-get install -y --no-install-recommends musl-tools musl-dev pkg-config ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && rustup target add x86_64-unknown-linux-musl
WORKDIR /src
COPY server/Cargo.toml server/Cargo.lock ./
RUN mkdir src && echo 'fn main(){}' > src/main.rs \
 && cargo build --release --target x86_64-unknown-linux-musl \
 && rm -rf src
COPY server/ ./
COPY --from=web /web/dist ./static
RUN cargo build --release --target x86_64-unknown-linux-musl --locked \
 && mkdir -p /out/data

# ---------- 3. рантайм ----------
FROM scratch
COPY --from=build /src/target/x86_64-unknown-linux-musl/release/mm-server /mm-server
COPY --chown=10001:10001 --from=build /out/data /data
ENV MM_DB=/data/mm.db \
    MM_BIND=0.0.0.0:8080 \
    MM_LOG=info \
    MM_LOG_FORMAT=pretty
EXPOSE 8080
USER 10001:10001
ENTRYPOINT ["/mm-server"]
```

| Решение | Причина |
|---|---|
| `x86_64-unknown-linux-musl` | статическая линковка, работает в `scratch` без glibc |
| `musl-tools` + `CC_x86_64_unknown_linux_musl` | `sqlx` с bundled SQLite компилирует C; нужен `musl-gcc` |
| `rust-embed` | статика внутри бинаря, том нужен только под `/data` |
| `USER 10001:10001` | не root; в `scratch` нет `/etc/passwd`, поэтому числовой uid |
| `scratch` | нет shell и пакетного менеджера; вход только через HTTP |
| `ca-certificates` не копируются | сервер не делает исходящих TLS-запросов; понадобятся при появлении SMTP/вебхуков |

Сборка — на dev-машине, на VPS попадает готовый образ. Почему не на VPS: одно ядро, ~1.2 ГБ свободной RAM, `target/` релизной сборки занимает несколько гигабайт и требует пикового RSS компилятора — это OOM или забитый диск. Плюс фронтенду нужен `node`.

```bash
# на dev
docker build -t mm:1.0.9 .
docker save mm:1.0.9 | gzip > mm-1.0.9.tar.gz
# на VPS
gunzip -c mm-1.0.9.tar.gz | docker load
```

## 4. Переменные окружения

Строго по контракту §13. Других переменных сервер не читает.

| Имя | Назначение | Дефолт | Секрет |
|---|---|---|---|
| `MM_DB` | путь к файлу SQLite | `/data/mm.db` | нет |
| `MM_BIND` | адрес и порт прослушивания | `0.0.0.0:8080` | нет |
| `MM_PUBLIC_URL` | внешний адрес: Origin-allowlist для WS и абсолютные ссылки | — (обязательна) | нет |
| `MM_INVITE` | стартовый инвайт; действует, пока не использован, в том числе после рестарта | — (обязательна) | **да** |
| `MM_LOG` | фильтр `tracing` | `info` | нет |
| `MM_LOG_FORMAT` | `pretty` или `json` | `pretty` | нет |
| `MM_COOKIE_SECURE` | флаг `Secure` у cookie сессии | `false` | нет |
| `MM_TRUST_PROXY` | читать `X-Forwarded-For` для `ip` | `false` | нет |
| `MM_STATIC_DIR` | каталог собранного SPA для `/admin` и `/` | не задан | нет |
| `MM_REGISTRATION` | режим регистрации: `open`, `invite`, `closed` | `open` | нет |
| `MM_SIGNUP_CODE` | общий код для знакомых; если задан, поле `code` при регистрации обязательно | не задан | **да** |

`MM_TRUST_PROXY=true` допустим только когда сервер не принимает соединения напрямую из интернета: иначе клиент подделает `X-Forwarded-For`, и в аудите будет чужой IP. `MM_COOKIE_SECURE=true` обязателен при TLS. `MM_PUBLIC_URL` входит в allowlist Origin для WS — опечатка ломает реалтайм.

Режим регистрации:

| `MM_REGISTRATION` | Кто может зарегистрироваться | Когда выбирать |
|---|---|---|
| `open` | любой, кто знает адрес; при заданном `MM_SIGNUP_CODE` — только с кодом | личный сервер с несколькими знакомыми |
| `invite` | только по одноразовому инвайту из админки | доступ выдаётся адресно, по одному человеку |
| `closed` | никто | состав зафиксирован, новые аккаунты не нужны |

Для личного сервера с несколькими знакомыми рабочий вариант — `open` плюс `MM_SIGNUP_CODE`: один общий код раздаётся знакомым, персональные инвайты не нужны, а случайный посетитель без кода не зарегистрируется. `closed` — когда состав больше не меняется. Режим не влияет на существующие аккаунты: смена не блокирует и не удаляет никого.

Оба параметра читаются один раз при старте. Правка env без рестарта ничего не меняет: нужен `docker compose up -d` (пересоздание контейнера) или `systemctl restart mm`.

### Первый запуск (bootstrap)

Пока в системе нет ни одного пользователя, `MM_REGISTRATION` не действует: сервер принимает регистрацию только по `MM_INVITE`. Первый созданный аккаунт получает `admin`. Порядок:

1. Задать `MM_INVITE` в `.env` (или `mm.env`) со случайным значением; не переиспользовать пример из документации.
2. Поднять сервер, зарегистрировать себя через эту ссылку/код — при `MM_REGISTRATION=open` и пустой БД сервер всё равно потребует инвайт.
3. Проверить, что аккаунт получил `admin`: `mm-cli me` (поле `role`) или `GET /api/v1/me` с cookie.
4. Только теперь настроить `MM_REGISTRATION` (`open` + `MM_SIGNUP_CODE`, либо `invite`, либо `closed`) и перезапустить сервер.

`MM_INVITE` после регистрации погашен (`used_at`) и больше не действует: значение можно сменить на новое или оставить как есть. Удалить переменную нельзя — контракт §13 объявляет её обязательной.

## 5. Тома и пути

| Путь | Что | Права |
|---|---|---|
| `/data` (хост: `./data`) | каталог состояния | владелец uid/gid `10001` |
| `/data/mm.db` | основная БД | `0640`, владелец `10001` |
| `/data/mm.db-wal` | WAL, появляется при работе | то же |
| `/data/mm.db-shm` | разделяемая память WAL | то же |

Бэкапится только `/data/mm.db` согласованным способом (§8). `-wal` и `-shm` — производные: отдельно не копировать, при открытии восстанавливаются из WAL.

```bash
sudo chown -R 10001:10001 /srv/mm/data
sudo chmod 750 /srv/mm/data
```

## 6. Логи

- `tracing` + `tracing-subscriber`, фильтр `MM_LOG`, формат `MM_LOG_FORMAT`.
- dev: `MM_LOG=debug`, `MM_LOG_FORMAT=pretty`.
- prod: `MM_LOG=info`, `MM_LOG_FORMAT=json` — строки разбираются без regex.
- Ротация: Docker — `max-size: 10m`, `max-file: 3` (в compose). При systemd — `logrotate`:

```text
/srv/mm/logs/mm.log {
    daily
    rotate 14
    compress
    missingok
    notifempty
    copytruncate
}
```

Логировать: старт и версию, `MM_BIND`, результат миграций, `request_id`, `user_id`, код ответа, длительность, подключение и отключение WS, отказы 401/403/429.

Не логировать: пароли и `X-Confirm-Password`, значения cookie, reset-токены, коды инвайтов целиком, тексты сообщений, `pass_hash`, `token_hash`. Инвайт-код и токен — только маскированными (`AB12…`) и только при отладке.

## 7. Healthcheck и readiness

| | liveness `/healthz` | readiness `/readyz` |
|---|---|---|
| Что проверяет | процесс жив и принимает HTTP | БД открыта, миграции применены, `SELECT 1` проходит |
| Ответ | `200 {"ok":true}` | `200` при готовности, `503` при недоступной БД |
| Трогает БД | нет | да |
| Кто использует | внешний монитор, проверка сразу после старта | Docker healthcheck, балансировщик, деплой |

Compose проверяет `/readyz`: контейнер с недоступной БД помечается `unhealthy`, но не перезапускается автоматически — `restart: unless-stopped` реагирует на выход процесса, а не на healthcheck. Падение по healthcheck обрабатывает оркестратор или systemd с внешней проверкой.

```bash
curl -fsS http://127.0.0.1:8081/healthz     # 200 {"ok":true}
curl -fsS http://127.0.0.1:8081/readyz      # 200, иначе 503
docker inspect --format '{{.State.Health.Status}}' mm
```

Проверка логики после деплоя:

```bash
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:8081/api/v1/me   # ожидается 401
```

## 8. Бэкап

Согласованный снимок живой БД (WAL включён) — только через API SQLite:

```bash
mkdir -p /srv/mm/backups
sqlite3 /srv/mm/data/mm.db ".backup '/srv/mm/backups/mm-$(date +%F-%H%M).db'"
sqlite3 /srv/mm/backups/mm-2026-12-02-0400.db "PRAGMA integrity_check;"   # ожидается ok
```

`sqlite3` ставится на хост (`apt install sqlite3`) — в `scratch`-образе его нет.

Почему `cp` опасен: при `journal_mode=WAL` свежие транзакции лежат в `mm.db-wal`. Копия только `mm.db` теряет всё после последнего checkpoint; копирование во время записи даёт рваный файл. `.backup` берёт блокировку и снимает консистентный снимок.

Расписание: ежедневно в 04:00, хранить 14 последних копий и одну месячную.

```cron
0 4 * * * sqlite3 /srv/mm/data/mm.db ".backup '/srv/mm/backups/mm-$(date +\%F).db'" && find /srv/mm/backups -name 'mm-*.db' -mtime +14 -delete
```

Проверка восстановления — после каждой смены схемы и раз в месяц:

```bash
cp /srv/mm/backups/mm-2026-12-02.db /tmp/restore-test.db
sqlite3 /tmp/restore-test.db "PRAGMA integrity_check; SELECT count(*) FROM users; SELECT count(*) FROM messages;"
rm /tmp/restore-test.db
```

Копия, которую ни разу не восстанавливали, бэкапом не считается.

Бэкапы не шифруются — осознанное решение ([[DECISIONS|ADR-025]]). Каталог `/srv/mm/backups` защищён правами `700`, но файл содержит переписку в открытом виде. Это приемлемо, пока сервер личный и доступ к нему имеет один человек.

Рост БД не ограничен сверху: `audit_log` не чистится никогда (контракт §8), удалённые пользователи остаются строками с `deleted_at`, сообщения при удалении аккаунта не стираются. Диск планируется с запасом (§15).

## 9. Обновление

Порядок не переставлять:

```bash
# 1. бэкап
sqlite3 /srv/mm/data/mm.db ".backup '/srv/mm/backups/pre-update-$(date +%F-%H%M).db'"
# 2. образ
gunzip -c mm-1.0.9.tar.gz | docker load
# 3. миграции применяются при старте (sqlx::migrate!), только вперёд
docker compose up -d
# 4. готовность
curl -fsS http://127.0.0.1:8081/readyz
docker compose logs --tail=50 mm
# 5. клиент: вход, отправка и получение сообщения, админка: users/sessions/invites/stats/audit
```

Миграции только вперёд. Откат бинаря при уже применённой миграции допустим, лишь если миграция аддитивная (новые таблицы или nullable-колонки). Иначе откат = восстановление БД из бэкапа шага 1.

```bash
docker compose down
# image: mm:1.0.9 → mm:1.0.8
docker compose up -d
```

Теги не перезаписывать: предыдущий образ остаётся на диске, пока новая версия не отработала неделю.

### Android APK

Release-keystore лежит в `C:\Users\Amarok\Documents\Mane\keys\`:

- `mane-release.jks` — ключ `mane`, RSA 4096, SHA-256
  `19:A7:0F:2A:A3:FF:AC:C8:0C:8A:03:E3:2F:50:AA:A4:AA:FF:45:51:21:D4:A3:51:2D:AE:7A:1E:6E:6B:79:2B`;
- `keystore-password.txt`, `keystore.env`, `keystore-base64.txt` — не в git.

GitHub → Settings → Secrets and variables → Actions:

| Secret | Значение |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | содержимое `keystore-base64.txt` |
| `ANDROID_KEYSTORE_PASSWORD` | пароль из `keystore-password.txt` |
| `ANDROID_KEY_ALIAS` | `mane` |
| `ANDROID_KEY_PASSWORD` | тот же пароль |

По тегу `v*` job `android` собирает подписанный APK, генерирует
`android.json` и прикладывает оба файла к релизу. Приложение проверяет
`releases/latest/download/android.json`, скачивает APK, сверяет sha256 и
запускает системный установщик. Автоустановки нет.

Правила: один и тот же keystore навсегда, `versionCode` только растёт,
debug- и release-подписи несовместимы, откат версии Android блокирует.

## 10. Публикация: проброс портов (основной)

Белый статический IP есть, поэтому посредник не нужен: TLS на своём Caddy, трафик идёт напрямую.

```
интернет → 203.0.113.10:443 → роутер 192.168.1.1 → 192.168.1.10:443 (Caddy) → mm:8080
```

Порядок:

1. **Закрепить адрес.** DHCP reservation в роутере: `192.168.1.10` за MAC сетевой карты. Иначе после перезагрузки проброс смотрит в пустоту.
2. **Проброс на роутере:** внешний `443/tcp` → `192.168.1.10:443`. Больше ничего не пробрасывать: ни `8081`, ни `8080`, ни `3389`, ни `445`, ни диапазоны.
3. **DNS.** DuckDNS: A-запись на `203.0.113.10`. IP статический — обновлятор не нужен, запись ставится один раз. Подойдёт и `203-0-113-10.sslip.io` без регистрации, но DuckDNS выглядит приличнее.
4. **TLS.** Caddy с DNS-01 через DuckDNS (`caddy-dns/duckdns`), порт `80` не открывается и не нужен.
5. **Compose:** `mm` публикуется только на loopback (`127.0.0.1:8081:8080`) для локального CLI; `caddy` — единственный, кто слушает `0.0.0.0:443`, и ходит в `mm:8080` по внутренней сети.
6. **Брандмауэр Windows:** входящее правило только `443/tcp`, профиль Private. Docker Desktop публикует порты через WSL2, и правила брандмауэра на них распространяются не всегда — поэтому приложение и не публикуется наружу напрямую, наружу смотрит только Caddy.
7. **Проверка снаружи:** с телефона в мобильной сети открыть `https://<имя>.duckdns.org`. Не из домашней Wi-Fi.
8. **Переменные:** `MM_PUBLIC_URL=https://<имя>.duckdns.org`, `MM_COOKIE_SECURE=true`, `MM_TRUST_PROXY=true`.

Что важно понимать:

- UPnP на роутере оставлен включённым по решению владельца. Приложение его не использует: сервер слушает `127.0.0.1:8081`, Docker публикует порты через NAT WSL, а не через UPnP. Порт снаружи может появиться только вручную или по запросу другой программы — это и надо проверять при странностях.
- Машина становится доступна из интернета на одном порту. Всё остальное закрыто брандмауэром — это и есть причина, по которой он должен быть включён всегда.
- Выборочный VPN на входящие не влияет: соединение приходит на роутер, а не через туннель. Проверить одно: маршрут `192.168.1.0/24` не должен уходить в VPN, иначе локальные проверки будут ломаться.
- Провайдер может отобрать белый IP или перевести на CGNAT. Тогда — вариант из §11.
- Если IP сменится (обещали статический, но провайдеры разные) — DuckDNS обновляется одной командой; для автоматизации оставить cron раз в сутки.

### Если проброс невозможен: cloudflared

Нужен при CGNAT, запрете на роутере или нежелании открывать порт. Плюс: ни одного входящего порта. Минус: посредник видит трафик в открытом виде, и нужен домен в Cloudflare — DuckDNS не подойдёт.

1. Домен в Cloudflare, NS переключены.
2. Zero Trust → Networks → Tunnels → Create tunnel, тип `cloudflared`. Забрать credentials.
3. Публичный хостнейм `chat.example.com` → service `http://mm:8080`.
4. Файлы на VPS: `/srv/cloudflared/config.yml`, `/srv/cloudflared/<uuid>.json` (права `600`).

```yaml
tunnel: 00000000-0000-0000-0000-000000000000
credentials-file: /srv/cloudflared/00000000-0000-0000-0000-000000000000.json
ingress:
  - hostname: chat.example.com
    service: http://mm:8080
  - service: http_status:404
```

5. Сервис в compose:

```yaml
  cloudflared:
    image: cloudflare/cloudflared:latest
    restart: unless-stopped
    command: tunnel --no-autoupdate --config /etc/cloudflared/config.yml run
    volumes:
      - ./cloudflared:/etc/cloudflared:ro
    depends_on:
      - mm
```

У `mm` убрать `ports`, оставить общую docker-сеть и `expose: ["8080"]`.

Как идёт трафик: TLS терминируется на стороне Cloudflare; между `cloudflared` и `mm` трафик идёт по локальной docker-сети в открытом виде. Открытый текст виден Cloudflare — это осознанный компромисс ([[SECURITY|Безопасность]] §1, §2). Основной вариант — проброс из §10, он ничем не хуже и ни от кого не зависит.

`MM_TRUST_PROXY=true` (иначе в аудите будет IP контейнера `cloudflared`), `MM_PUBLIC_URL=https://chat.example.com`, `MM_COOKIE_SECURE=true`.

Ограничения: WebSocket поддерживается, idle-соединение режется примерно на 100 с — приложение держит его ping каждые 25 с; зависимость от стороннего сервиса и его правил.

### Временный доступ из локальной сети

Для просмотра с телефона, без выхода в интернет:

1. В `docker-compose.yml` порт публикуется на LAN-адрес, а не на loopback:
   ```yaml
   ports:
     - "192.168.1.10:8081:8080"
   ```
2. `MM_PUBLIC_URL` меняется на `http://192.168.1.10:8081` — иначе WebSocket откажет по `Origin`.
3. Брандмауэр: одно входящее правило на `8081/tcp` только для `192.168.1.0/24`, профиль Private. Docker Desktop обычно уже имеет своё разрешение (`com.docker.backend`), но правило не лишнее:
   ```powershell
   New-NetFirewallRule -DisplayName "Mane Messenger LAN 8081" -Direction Inbound -Action Allow -Protocol TCP -LocalPort 8081 -RemoteAddress 192.168.1.0/24 -Profile Private
   ```
4. Телефон в той же Wi-Fi → `http://192.168.1.10:8081/admin`.

Откат: вернуть `127.0.0.1:8081:8080`, `MM_PUBLIC_URL=http://localhost:8081`, удалить правило (`Remove-NetFirewallRule -DisplayName "Mane Messenger LAN 8081"`) и перезапустить контейнер.

Проброс на роутере при этом не нужен и не делается — доступ только внутри дома.

## 11. TLS и DNS: DuckDNS + Caddy

Конфиги для проброса из §10. Посредника нет, ключи на своей машине, нужен открытый `443`.

1. A-запись через API DuckDNS (пустой `ip` — подставить текущий адрес; при статическом IP достаточно выполнить один раз):

```bash
curl -fsS "https://www.duckdns.org/update?domains=messenger&token=$DUCKDNS_TOKEN&ip="
```

2. IP статический — периодическое обновление не требуется. Если провайдер всё же сменит адрес, повторить тот же запрос вручную.
3. Caddy с DNS-01 challenge (модуль `caddy-dns/duckdns`):

```dockerfile
FROM caddy:2-builder AS builder
RUN xcaddy build --with github.com/caddy-dns/duckdns
FROM caddy:2
COPY --from=builder /usr/bin/caddy /usr/bin/caddy
```

```caddyfile
messenger.duckdns.org {
	encode zstd gzip

	header {
		Strict-Transport-Security "max-age=31536000; includeSubDomains"
		X-Content-Type-Options "nosniff"
		Referrer-Policy "no-referrer"
		X-Frame-Options "DENY"
		-Server
	}

	# Админка — только с домашнего статического IP владельца.
	# Телефон/гости не попадут: 403. Добавлять адреса в этот список осознанно.
	@admin path /admin*
	handle @admin {
		@notHome not remote_ip 203.0.113.10
		respond @notHome 403
		reverse_proxy mm:8080 {
			header_up X-Forwarded-For {remote_host}
		}
	}

	handle {
		reverse_proxy mm:8080 {
			header_up X-Forwarded-For {remote_host}
		}
	}

	tls {
		dns duckdns {$DUCKDNS_TOKEN}
	}
}
```

`header_up X-Forwarded-For {remote_host}` **перезаписывает** заголовок, а не дописывает: иначе клиент пришлёт свой `X-Forwarded-For` и обойдёт лимиты по IP. Серверу `MM_TRUST_PROXY=true` можно ставить только когда он действительно стоит за этим прокси — иначе любой сможет подделать адрес и обойти rate limit.

4. Порты: только `443`. `80` не нужен — DNS-01 не использует HTTP-проверку. Следствие: редиректа `http→https` нет.

5. Проверить, что подмена заголовка не работает:

```bash
curl -s -H 'X-Forwarded-For: 1.2.3.4' https://messenger.duckdns.org/healthz
# в логе сервера должен быть реальный IP, а не 1.2.3.4
```

`MM_TRUST_PROXY=true`, `MM_PUBLIC_URL=https://messenger.duckdns.org`, `MM_COOKIE_SECURE=true`.

## 12. Миграция на VPS

1. `ss -tulpn` — зафиксировать занятые порты (3x-ui, ssh). Приложению — `127.0.0.1:8080`, прокси — `443`.
2. Swap 1 ГБ:

```bash
sudo fallocate -l 1G /swapfile && sudo chmod 600 /swapfile
sudo mkswap /swapfile && sudo swapon /swapfile
echo '/swapfile none swap sw 0 0' | sudo tee -a /etc/fstab
echo 'vm.swappiness=10' | sudo tee -a /etc/sysctl.conf
```

3. Пользователь `mm` без shell; каталоги `/srv/mm/{data,logs}`, `data` — владелец `10001:10001`.
4. Перенос `data/`: остановить сервер на источнике, снять `.backup`, перенести файл, проверить `PRAGMA integrity_check`.
5. Бинарь `/srv/mm/mm-server` (`755`), `/srv/mm/mm.env` (`600`).
6. Юнит `/etc/systemd/system/mm.service`:

```ini
[Unit]
Description=Mane Messenger server
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=mm
Group=mm
WorkingDirectory=/srv/mm
EnvironmentFile=/srv/mm/mm.env
ExecStart=/srv/mm/mm-server
Restart=always
RestartSec=3
MemoryMax=512M
MemoryHigh=384M
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
ReadWritePaths=/srv/mm/data /srv/mm/logs
LimitNOFILE=4096

[Install]
WantedBy=multi-user.target
```

7. `mm.env`:

```bash
MM_DB=/srv/mm/data/mm.db
MM_BIND=127.0.0.1:8080
MM_PUBLIC_URL=https://chat.example.com
MM_INVITE=<стартовый инвайт>
MM_LOG=info
MM_LOG_FORMAT=json
MM_COOKIE_SECURE=true
MM_TRUST_PROXY=true
```

8. `systemctl daemon-reload && systemctl enable --now mm`, затем `systemctl status mm`, `journalctl -u mm -n 50`, `curl -fsS http://127.0.0.1:8080/readyz`.
9. Поднять прокси (A или B), проверить вход с телефона по мобильной сети.
10. Замерить бюджет: `systemctl show mm -p MemoryCurrent`, `free -m`, `df -h` (§15).
11. Закрыть `8080` файрволом снаружи (`ufw deny 8080`), оставить `443` и `ssh`.

## 13. Семафор Argon2id и память

Argon2id с `m=65536` КиБ (64 МиБ) на одну проверку. Семафор пропускает не более двух одновременных хеширований, третье ждёт своей очереди. Это защищает от всплеска: без семафора десять параллельных входов забрали бы 640 МиБ.

Расчёт предела памяти на VPS:

| Слагаемое | МиБ |
|---|---|
| Две арены Argon2id (2 × 64) | 128 |
| Базовый RSS процесса: tokio, axum, sqlx-пул, вшитая статика | 40–70 |
| Буферы: тела запросов до 64 КиБ, кадры WS до 64 КиБ, соединения | 10–30 |
| Фрагментация аллокатора, стеки потоков, временные буферы | 30–50 |
| Итого пик | ≈ 210–280 |

`MemoryMax=512M` даёт примерно двукратный запас к пику: всплеск не превращается в OOM-kill, а `MemoryHigh=384M` начинает притормаживать аллокации раньше. `MemoryMax=200M` не годится: 128 МиБ арен плюс базовая память уже дают ~200 МиБ, то есть два одновременных подтверждения пароля гарантированно упираются в лимит.

Бюджет VPS при этом сходится: 2 ГБ всего − ~800 МБ 3x-ui − ~300 МБ система − 512 МБ предел процесса ≈ 400 МБ запаса, плюс 1 ГБ swap.

Что проверить на живой системе:

```bash
systemctl show mm -p MemoryCurrent -p MemoryMax
journalctl -u mm | grep -i -E 'oom|killed process'
```

Если в логах есть OOM или `MemoryCurrent` упирается в `MemoryMax` при обычной работе — это не повод молча поднимать лимит: сначала смотреть, не вызван ли рост утечкой в WS или ростом `ws_connections`.

## 14. Диагностика

| Симптом | Вероятная причина | Действие |
|---|---|---|
| Сайт не открывается, ошибка TLS | прокси не запущен, DNS не обновился, `443` закрыт | `docker compose ps`, `dig +short <домен>`, `ss -tulpn` |
| `502` от Caddy/cloudflared | `mm` упал или слушает другой адрес | `docker compose logs mm`, `curl 127.0.0.1:8080/healthz` |
| `/healthz` отвечает, `/readyz` — `503` | БД не открылась, миграция не применилась, нет прав на `/data` | логи старта, `ls -l /data`, `PRAGMA integrity_check` |
| `/readyz` отвечает, API — `500` | ошибка в SQL, рассинхрон схемы | `MM_LOG=debug`, `sqlx`-ошибка в логах |
| Бесконечный реконнект WS | Origin не в allowlist, cookie `Secure` на http, прокси режет WS | `403 forbidden` в логах на `/stream`; сверить `MM_PUBLIC_URL` |
| `confirm_required` на каждом действии | заголовок `X-Confirm-Password` не отправляется | проверить запрос в DevTools, поле пароля в модальном окне |
| `403 forbidden` на мутациях | нет `X-Requested-With: mm` | добавить заголовок во все `POST`/`DELETE` |
| `429` с `Retry-After` | сработал лимит: 5/15 мин на вход (IP+email), 5/час на регистрацию (IP) или 300/мин на сессию | подождать `Retry-After`, проверить, не долбит ли клиент |
| `database is locked` | второй процесс на том же файле, внешний `sqlite3` без таймаута | один сервер на файл; `busy_timeout=5000` уже в контракте |
| `docker compose build` падает на `apt-get` с `exit code: 100` | BuildKit подставляет прокси из настроек Docker Desktop, а он недоступен | передать прокси только сборке: `$env:HTTP_PROXY="http://192.168.1.10:10809"; $env:HTTPS_PROXY=$env:HTTP_PROXY; docker compose build`. Настройки Docker Desktop не менять |
| Кончилось место | старые образы, бэкапы, WAL, рост `audit_log` | `docker system df`, `du -sh /srv/mm/*`, `PRAGMA wal_checkpoint(TRUNCATE)` |
| Высокий RSS | очередь на семафоре Argon2id, утечка WS | §13, `systemctl show mm -p MemoryCurrent` |
| Процесс убит OOM | `MemoryMax=512M` и пик хеширования | `journalctl -u mm --grep oom`, разбор по §13 |
| В аудите IP контейнера | `MM_TRUST_PROXY=false` за прокси | выставить `true` (только при закрытом прямом доступе) |
| Вход не работает после переезда | `MM_COOKIE_SECURE=false` на TLS, старый `MM_PUBLIC_URL` | исправить env, рестарт, очистить cookie |

## 15. Бюджет ресурсов

| Ресурс | dev | VPS | При превышении |
|---|---|---|---|
| RSS сервера | ориентир ≤ 300 МБ | `MemoryMax=512M`, `MemoryHigh=384M` | OOM-kill юнита, рестарт |
| Пик на два хеширования | +128 МиБ | +128 МиБ | третье ждёт семафор, а не падает |
| CPU | несколько ядер | 1 ядро | Argon2id занимает ядро ~на секунду; входы сериализуются |
| Диск `data/` | не ограничен | 25 ГБ, ~1.2 ГБ свободно на старте | рост медленный: текст ≤ 4096 байт на сообщение, `audit_log` не чистится |
| Сеть | localhost | малый исходящий трафик, WS держит соединение | — |

Числа — пределы и расчётные оценки, а не замеры. Мерить: `docker stats mm` в dev; `systemctl show mm -p MemoryCurrent`, `free -m`, `du -sh /srv/mm/data` на VPS.

## 16. CLI `mm-cli`

Назначение: тот же протокол без UI — сценарии в тестах, автоматизация (проверка доставки, отправка из скрипта), работа на машине без графического клиента. Отдельной реализации протокола нет: крейт `mm-cli` ходит через `mm-api` — тот же HTTP-клиент, что у Tauri-ядра (контракт §17). Поэтому расхождение протокола ловят оба клиента сразу, а не «когда-нибудь в CLI».

Установка на Windows:

```powershell
New-Item -ItemType Directory -Force "$env:LOCALAPPDATA\Programs\mm-cli" | Out-Null
Copy-Item .\mm-cli.exe "$env:LOCALAPPDATA\Programs\mm-cli\mm-cli.exe"
[Environment]::SetEnvironmentVariable('Path',
  "$env:LOCALAPPDATA\Programs\mm-cli;" + [Environment]::GetEnvironmentVariable('Path','User'), 'User')
mm-cli --help
```

Сессия: `mm-cli login` пишет файл `%APPDATA%\ManeMessenger\cli-session.json` — адрес сервера и токен. Токен эквивалентен cookie `mm_session`, поэтому доступ к файлу = доступ к аккаунту. Права только владельцу:

```powershell
icacls "$env:APPDATA\Messenger\cli-session.json" /inheritance:r /grant:r "$($env:USERNAME):F"
```

Файл не бэкапить и не синхронизировать (OneDrive, git, общие папки). `mm-cli logout` удаляет файл.

Переменные: `MM_SERVER_URL`, `MM_TOKEN` (вместо файла), `MM_CONFIRM_PASSWORD` — только для автоматизации, см. [[SECURITY|Безопасность]] §4.

Админ-команды (`mm-cli admin users|disable|enable|delete|reset-password|sessions|revoke|invites|stats|audit`) требуют пароль: `--confirm-password` спрашивает интерактивно, без эха. Значение уходит в `X-Confirm-Password`.

Коды выхода: `0` успех, `1` ошибка, `2` неверные аргументы, `3` не аутентифицирован, `4` нет прав, `5` не найдено, `6` лимит, `7` сеть. Полный контракт — [[SPEC-CLI|CLI]].

## 17. Открытые вопросы

Нет. Бэкапы не шифруются ([[DECISIONS|ADR-025]]), `.msi` не подписан ([[DECISIONS|ADR-026]]). Оба решения пересматриваются при появлении третьей стороны.

## 18. Место на диске при разработке

`cargo build/check` и `tauri build` создают десятки гигабайт артефактов.
Само приложение столько не весит: установщик ~7 МБ.

Что занимает место:

| Путь | Что | Можно удалять |
|---|---|---|
| `client/target` | сборка Tauri (debug/release, бандлы) | да, пересоберётся |
| `target` | сборка сервера и тестов | да, пересоберётся |
| `client/src-tauri/target` | проверки крейта | да |
| `client/node_modules` | npm-зависимости | да, `npm ci` |
| `client/dist` | собранный веб | да, `npm run build` |

Безопасная очистка:

```powershell
# закрыть запущенные app.exe и остановить сборки
cargo clean                      # корневой target
cargo clean --manifest-path client/src-tauri/Cargo.toml
Remove-Item client/target -Recurse -Force   # Tauri-артефакты
```

Не удалять: `data/` (локальная БД), `.env`, `Docs/`.
После очистки первая сборка будет дольше обычного.
