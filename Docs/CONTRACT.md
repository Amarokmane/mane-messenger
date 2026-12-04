---
title: Контракт
type: reference
status: draft
tags: [architecture, protocol, data, constraints]
created: 2026-12-02
updated: 2026-12-04
---

# Контракт

Единственный источник числовых и именованных значений. Все документы в `Docs/` обязаны совпадать с этим файлом.
Расхождение — ошибка в документе, а не в контракте. Изменение контракта — только через [[DECISIONS|DECISIONS]].

**Версия контракта:** 18 (2026-12-04). Что изменилось в v18: конфиденциальность (M28) — `GET/PATCH /api/v1/me/privacy`, `PUT/DELETE /api/v1/me/privacy/exceptions/{subject_id}[/{rule}]`, таблицы `user_privacy`/`privacy_exceptions`, правила `messages|groups|presence|invites|forward` со значениями `all|contacts|nobody` (по умолчанию всё `all`), поле `can_forward` в DTO сообщения, ошибка `forward_denied`; контакт — наличие общей direct-беседы, персональные исключения перекрывают правило. В v17: стикеры (M24) — личные наборы `GET/POST /api/v1/sticker-packs`, `PATCH/DELETE /api/v1/sticker-packs/{id}`, `POST /api/v1/sticker-packs/{id}/stickers`, `DELETE /api/v1/stickers/{id}`; таблицы `sticker_packs`/`stickers`; лимиты 50 наборов × 120 стикеров, ≤512 КБ, PNG/WebP; `kind='sticker'` с `payload={"sticker_id"}` при отправке и `payload.sticker={id,blob_sha,url,width,height}` в DTO; получатели видят картинку по ACL вложения сообщения; push-превью «Стикер». В v16: устройства и сессии (M23) — необязательные `device_id`/`device_name` (≤64 символов, тело приоритетнее заголовков `X-Device-Id`/`X-Device-Name`) в `POST /api/v1/auth/login` и `/register`, поля `sessions.device_id`/`device_name`, поля `device_id`/`device_name` в DTO сессии, `push_subscriptions.session_id`/`device_id`, push «Новый вход» на другие устройства. В v15: голосовые (M21) — `attachments.duration_ms`/`waveform` (JSON-массив 0–100, до 80 значений), `kind='audio'` по `audio/*`, необязательные `{duration_ms,waveform}` в `POST /api/v1/uploads/{id}/complete`, поля `duration_ms`/`waveform` в DTO вложения; события (M27) — `POST /api/v1/messages/{id}/attend` `{status:"going"|"declined"|"none"}` → `{attendance:{count,my_status}}`, поле `attendance` в DTO сообщения `kind='event'`, WS `message.event`, таблицы `event_attendees` и `event_reminders`, push-напоминания за 15 минут и в момент начала. В v14: редактирование и закрепление (M20) — `PATCH /api/v1/messages/{id}` `{body}` (только автор, `kind='text'`, 1–4096 байт, не удалённое «у всех»; ответ `{message}`, поле `edited_at` в DTO, WS `message.edited`), `PATCH /api/v1/conversations/{id}/pin` `{message_id}` (direct — любой участник, группа — owner/admin; ответ `{pinned_message}`), поля `pinned_message_id`/`pinned_message` в DTO беседы, `conversations.pinned_message_id`, `messages.edited_at`. В v13: непрочитанное (M19) — поле `first_unread_id` в DTO беседы: id первого сообщения от других участников после `conversation_members.last_read_id` (без `kind='system'`, удалённых и скрытых; для «Избранного» всегда `null`). `unread` не меняется. В v12: «Избранное» (M18) — `POST /api/v1/conversations/self` → 200 `{conversation}`, идемпотентная direct-беседа `(user_id, user_id)`, поле `saved` в DTO беседы, unread всегда 0, push не отправляется. В v11: mute и упоминания (M17) — `PATCH /api/v1/conversations/{id}/mute`, поле `muted` в DTO беседы, поле `mentions` в DTO сообщения, push замьюченным участникам только при упоминании. В v10: серверный поиск по сообщениям (M16) — `GET /api/v1/messages/search`, FTS5-индекс `messages_fts` (contentless, триггеры на insert/delete/update), фразовый запрос 2–100 символов, фильтр по беседе, пагинация `before`, ответ `{items:[{id,conversation_id,sent_at,sender_id,sender_name,snippet}],has_more}`. В v9: приём приглашений существующим пользователем и групповые ссылки (M15) — `POST /api/v1/invites/{code}/accept` → 200 `{conversation_id}`, `POST /api/v1/conversations/{id}/invites` (7 дней, до 10 активных, только `owner`/`admin`), поле `conversation` в публичной карточке, `invites.conversation_id`, регистрация по групповому коду сразу добавляет в группу; direct-коды остались одноразовыми. В v8: аватар группы (M14) — `PUT`/`DELETE`/`GET /api/v1/conversations/{id}/avatar`, поле `avatar_url` у группы в DTO беседы с версией `?v=<avatar_updated_at>`, допустимые типы PNG/JPEG/WebP, только owner/admin. В v7: сообщения-объекты M9 (`kind` из `event|geo|poll|contact`, JSON-payload в `body`, `payload`/`poll`/`excerpt` в DTO, `POST /api/v1/messages/{id}/vote`, таблица `poll_votes`, WS `message.poll`). В v6: групповые чаты (`POST /api/v1/groups`, участники и роли `owner`/`admin`/`member`, переименование, системные сообщения `kind='system'`, непрочитанные по `conversation_members.last_read_id`, поле `sender` у сообщения, событие WS `conversation.updated`). В v5: пользовательские приглашения по ссылке (`POST /api/v1/invites`, публичный `GET /api/v1/invites/{code}`), регистрация по коду в режиме `open` гасит инвайт и создаёт direct-беседу с пригласившим. В v4: удаление сообщений `scope=me|all` без стирания из БД, таблица `message_hidden`, просмотр переписки пользователя в админке, файлы и медиа (`blobs`, `thumbs`, `attachments`, `uploads`), паддинг сообщений до 4 КБ, `attachment` в объекте сообщения, серверное удаление беседы (`conversation_hidden`), `last_seen` и публичный ник в профиле, админские `blobs` и `uploads` для ручной чистки.

Что изменилось в v3: самостоятельная регистрация вместо обязательного инвайта, режимы `MM_REGISTRATION` и `MM_SIGNUP_CODE`, состояние `failed` и поле `status` у сообщения, кадр `message.failed`, CLI-клиент `mm-cli` и общий крейт `mm-api`, эндпоинт `GET /auth/config`, bootstrap-инвайт для первого аккаунта, свои сессии и смена своего пароля в профиле, токен `--warning`.

Что изменилось в v2: кадр `delivered`, `pong`, догон `after`, чтение на уровне беседы, `POST /auth/reset-password`, разделение `unauthenticated` и `invalid_credentials`, `sessions.id`, `users.deleted_at`, `conversations.updated_at`, `audit_log.result`, `/readyz`, `MM_BIND`, `MM_LOG_FORMAT`, `MM_TRUST_PROXY`, лимиты полей и тел, подтверждение пароля по заголовку, коды `invalid_token` и `payload_too_large`, коды закрытия WS `1008`/`1009`, `conversations.direct_key`, поля reset-токена в `users`, лимит регистрации, единый список action-кодов в §8.

## 1. Что строим

Mane Messenger — личный мессенджер для владельца и его знакомых: несколько человек, не публичный сервис. Регистрация самостоятельная и закрывается режимом `MM_REGISTRATION`.

| Компонент | Технология | Где живёт |
|---|---|---|
| Сервер | Rust, axum 0.8, tokio, sqlx 0.8 (sqlite), argon2 0.5 | Docker сейчас, VPS потом |
| Windows-клиент | Tauri 2, Rust-ядро, Svelte 5 (runes), Vite, Tailwind 4 | `.msi` |
| Админ-панель | тот же Svelte-бандл, маршрут `/admin`, отдаёт сервер | браузер |
| CLI | Rust, крейт `mm-cli` поверх `mm-api` | терминал, тесты, агенты |

**Вне MVP:** E2E, веб-клиент для переписки, Android, звонки, файлы, группы, мультидевайс.
Схема и API к ним готовы: `messages.body` — `BLOB`, `conversations.kind` — `direct | group`.

## 2. Среда

| Параметр | Значение |
|---|---|
| Порт сервера (host, dev) | `8081` → контейнер `8080` |
| Адрес прослушивания в контейнере | `MM_BIND=0.0.0.0:8080` |
| Порт Vite | `5173` |
| `8080` на хосте | занят `omni-tools`, не использовать |
| Docker | 29.10, Compose v5.8 |
| Клиент | Windows 11, WebView2 158, MSVC VS 18 |
| VPS (позже) | 2 ГБ RAM, 1 ядро, 25 ГБ SSD, свободно ~1.2 ГБ, рядом 3x-ui |

CORS не включается нигде: браузер ходит только на свой origin, а Tauri-клиент не делает браузерных запросов — HTTP выполняет Rust-ядро.

## 3. Роли и личности

- Аккаунт: `email` (нормализуется в нижний регистр, UNIQUE) + `password` + `display_name`. Email — это логин и не показывается другим пользователям.
- `username` — публичный ник, UNIQUE, 3–24 символа (латиница, цифры, `_`), в нижнем регистре. Необязателен при регистрации, задаётся в профиле. По нему ищут и по нему строятся ссылки. Появится в M2.
- `role`: `admin` | `user`. Первый зарегистрированный получает `admin`.
- Регистрация самостоятельная: пользователь создаёт аккаунт сам. Подтверждения почты нет.
- Пока в системе нет ни одного пользователя, регистрация требует `MM_INVITE` — иначе роль `admin` досталась бы первому постороннему, нашедшему адрес.
- Режим регистрации задаёт `MM_REGISTRATION`: `open` (по умолчанию) | `invite` (только по коду от админа) | `closed` (никто). Действует после появления первого аккаунта.
- Если задан `MM_SIGNUP_CODE`, при регистрации обязательно поле `code` — общий код для знакомых вместо персональных инвайтов.
- Восстановление пароля — вручную: админ выдаёт одноразовый токен. Восстановление по почте — в будущем, когда появится SMTP.
- Одно устройство на аккаунт. Мультидевайс не поддерживается.
- Удаление аккаунта — пометка, а не стирание: `deleted_at` заполняется, `email` и `display_name` сохраняются, вход запрещён (`403 account_deleted`), все сессии отзываются. История остаётся у собеседника, в интерфейсе рядом с именем показывается «Удалён».

## 4. Транспорт

- HTTP/1.1 + WebSocket, JSON UTF-8. Префикс `/api/v1`.
- TLS терминируется Caddy или cloudflared; приложение слушает plain HTTP.
- Сессия — cookie `mm_session`. Значение — base64url без padding, 43 символа.
- Tauri: Rust-ядро получает `Set-Cookie`, хранит значение в Credential Manager и отправляет заголовок `Cookie` вручную. UI в HTTP не ходит.
- `X-Requested-With: mm` обязателен на всех `POST` и `DELETE`.
- WebSocket проверяет `Origin`: допустимы origin из `MM_PUBLIC_URL` и `http://localhost:8081`. Отсутствие `Origin` допускается (нативные клиенты).

## 5. Эндпоинты

| Метод | Путь | Тело → Ответ |
|---|---|---|
| GET | `/healthz` | liveness, БД не трогает → `{"ok":true}` |
| GET | `/readyz` | проверка БД → `{"ok":true}` или 503 |
| GET | `/api/v1/auth/config` | без авторизации → 200 `{registration,signup_code_required,bootstrap_required}` |
| POST | `/api/v1/auth/register` | `{email,password,display_name,code?,device_id?,device_name?}` → 201 `{user}` |
| POST | `/api/v1/auth/login` | `{email,password,device_id?,device_name?}` → 200 `{user}` + `Set-Cookie` |
| POST | `/api/v1/auth/logout` | → 204 |
| POST | `/api/v1/auth/reset-password` | `{email,token,new_password}` → 204 |
| GET | `/api/v1/me` | → 200 `{user}` |
| GET | `/api/v1/me/privacy` | → 200 `{rules,exceptions:[privacy_exception]}` |
| PATCH | `/api/v1/me/privacy` | `{rules:{messages?,groups?,presence?,invites?,forward?}}` → 200 `{rules}`, частичное обновление |
| PUT | `/api/v1/me/privacy/exceptions/{subject_id}` | `{rule,effect}` → 200 `{exception}` |
| DELETE | `/api/v1/me/privacy/exceptions/{subject_id}/{rule}` | → 204, идемпотентно |
| POST | `/api/v1/auth/password` | `{current_password,new_password}` → 204, отзывает остальные сессии |
| GET | `/api/v1/auth/sessions` | свои сессии → 200 `{items:[session]}` |
| DELETE | `/api/v1/auth/sessions/{id}` | отзыв своей сессии → 204 |
| GET | `/api/v1/conversations` | → 200 `{items:[conversation]}` |
| POST | `/api/v1/conversations` | `{peer_email}` → 201 новый / 200 существующий `{conversation}` |
| POST | `/api/v1/conversations/self` | AuthUser; идемпотентно → 200 `{conversation}`, direct с самим собой (`saved:true`) |
| POST | `/api/v1/groups` | `{title,member_ids:[id]}` → 201 `{conversation}` |
| GET | `/api/v1/conversations/{id}` | → 200 `{conversation}`, только участник |
| PATCH | `/api/v1/conversations/{id}` | `{title}` → 204, только группа, owner/admin |
| DELETE | `/api/v1/conversations/{id}` | → 204, скрывает беседу у текущего пользователя |
| GET | `/api/v1/conversations/{id}/members` | → 200 `{items:[group_member]}`, только участник |
| POST | `/api/v1/conversations/{id}/members` | `{user_id}` → 201 `{member}`, только группа, owner/admin |
| DELETE | `/api/v1/conversations/{id}/members/{user_id}` | → 204, owner/admin или сам участник (выход) |
| PUT | `/api/v1/conversations/{id}/avatar` | сырые байты `image/png\|jpeg\|webp` ≤ 2 МиБ → 200 `{conversation}`, только группа, owner/admin |
| DELETE | `/api/v1/conversations/{id}/avatar` | → 204, только группа, owner/admin |
| GET | `/api/v1/conversations/{id}/avatar` | картинка + `ETag`/`Cache-Control: public, max-age=3600`; 404 без аватара; доступ публичный |
| GET | `/api/v1/conversations/{id}/messages` | `?before=<ulid>` или `?after=<ulid>`, `limit=50` → `{items,has_more}` |
| GET | `/api/v1/messages/search` | `?q=<2–100>&conversation_id?&before?&limit=20` → `{items:[{id,conversation_id,sent_at,sender_id,sender_name,snippet}],has_more}` |
| POST | `/api/v1/conversations/{id}/messages` | `{client_id,body?,kind?,payload?,attachment_ids?,reply_to_id?,forward_ids?}` → 201 новое / 200 повтор `{message,messages}` |
| POST | `/api/v1/conversations/{id}/read` | `{up_to:<ulid>}` → 204 |
| PATCH | `/api/v1/conversations/{id}/mute` | `{muted:true\|false}` → 204, только участник, меняет свою строку |
| PATCH | `/api/v1/conversations/{id}/pin` | `{message_id:<ulid>\|null}` → 200 `{pinned_message}`, direct — участник, группа — owner/admin |
| DELETE | `/api/v1/messages/{id}` | `{scope:"me"\|"all"}` → 204 |
| PATCH | `/api/v1/messages/{id}` | `{body}` → 200 `{message}`, только автор, `kind='text'`, 1–4096 байт |
| POST | `/api/v1/messages/{id}/vote` | `{options:[0,2]}` или `{option_index:0}` → 200 `{poll}` |
| POST | `/api/v1/messages/{id}/attend` | `{status:"going"\|"declined"\|"none"}` → 200 `{attendance:{count,my_status}}`, только участник и `kind='event'` |
| POST | `/api/v1/uploads` | `{size,mime,name}` → 201 `{upload_id,chunk_size}` |
| PUT | `/api/v1/uploads/{id}/{n}` | сырые байты чанка → 204 |
| POST | `/api/v1/uploads/{id}/complete` | `{duration_ms?,waveform?}` (только audio) → 201 `{attachment}` |
| DELETE | `/api/v1/uploads/{id}` | → 204 |
| GET | `/api/v1/attachments/{id}` | → 200 `{attachment}` |
| GET | `/api/v1/blobs/{sha256}` | тело, `Range`, `ETag`; истёк → 410 |
| GET | `/api/v1/thumbs/{sha256}` | превью 320px JPEG |
| GET | `/api/v1/sticker-packs` | свои наборы → 200 `{items:[sticker_pack]}` |
| POST | `/api/v1/sticker-packs` | `{title}` 1–64 → 201 `{pack}` |
| PATCH | `/api/v1/sticker-packs/{id}` | `{title?,hidden?}` → 200 `{pack}`, только свой набор |
| DELETE | `/api/v1/sticker-packs/{id}` | → 204, только свой набор |
| POST | `/api/v1/sticker-packs/{id}/stickers` | `{blob_sha}` → 201 `{sticker}`, блоб загружен этим пользователем |
| DELETE | `/api/v1/stickers/{id}` | → 204, только свой стикер |
| GET | `/api/v1/admin/users/{id}/conversations` | → 200 `{items:[conversation]}` |
| GET | `/api/v1/admin/conversations/{id}/messages` | `?before=&limit=` → 200 `{items,has_more}`, включая удалённые |
| WS | `/api/v1/stream` | cookie-auth, события |
| GET | `/api/v1/appearance/backgrounds` | → 200 `{items:[background]}` |
| GET | `/api/v1/appearance/backgrounds/{id}` | SVG, `ETag`, `Cache-Control: immutable` |
| GET | `/api/v1/me/appearance` | → 200 `{appearance,updated_at}` |
| PUT | `/api/v1/me/appearance` | `{appearance}` → 200 `{appearance,updated_at}` |
| GET | `/api/v1/gifs/search` | `?q=&limit=24` → 200 `{items:[gif]}` |
| GET | `/api/v1/gifs/{id}/preview` | прокси превью Giphy, `image/gif` |
| POST | `/api/v1/gifs` | `{id}` → 201 `{attachment}` |
| GET | `/api/v1/links/preview` | `?url=` → 200 `{preview}` или 204 |
| GET | `/api/v1/push/config` | → 200 `{enabled,public_key}` |
| POST | `/api/v1/push/subscribe` | `{endpoint,p256dh,auth,ua?}` → 204 |
| POST | `/api/v1/push/unsubscribe` | `{endpoint}` → 204 |
| POST | `/api/v1/push/test` | → 204, тестовое уведомление на свои подписки |
| GET | `/api/v1/admin/users` | `?q=&before=<ulid>&limit=50` → `{items,total}` |
| POST | `/api/v1/admin/users/{id}/disable` | `{disabled:bool}` → 204 |
| POST | `/api/v1/admin/users/{id}/reset-password` | → 200 `{token,expires_at}` |
| DELETE | `/api/v1/admin/users/{id}` | `{confirm_email}` → 204 |
| GET | `/api/v1/admin/sessions` | → `{items}` |
| DELETE | `/api/v1/admin/sessions/{id}` | → 204 |
| GET | `/api/v1/invites/{code}` | публичный; → 200 `{valid,used,expires_at,inviter,conversation}`; лимит по IP |
| POST | `/api/v1/invites` | → 201 `{invite:{code,url,expires_at}}`; direct, лимит 10 активных |
| POST | `/api/v1/invites/{code}/accept` | AuthUser; → 200 `{conversation_id}`; идемпотентно |
| POST | `/api/v1/conversations/{id}/invites` | группа, `owner`/`admin`; → 201 `{invite:{code,url,expires_at}}`; 7 дней, лимит 10 активных |
| GET | `/api/v1/admin/invites` | → `{items}` |
| POST | `/api/v1/admin/invites` | → 201 `{invite}` |
| GET | `/api/v1/admin/stats` | → 200 `{stats}` |
| GET | `/api/v1/admin/metrics` | `?minutes=5` → `{step_sec,items:[sample]}` |
| GET | `/api/v1/admin/audit` | `?before=<id>&limit=50` → `{items,has_more}` |
| GET | `/api/v1/admin/blobs` | `?before=<sha>&limit=50` → `{items,has_more}` |
| DELETE | `/api/v1/admin/blobs/{sha}` | → 204, удаляет блоб, превью и файлы; вложения помечаются `expired` |
| GET | `/api/v1/admin/uploads` | → `{items}` — незавершённые загрузки |
| DELETE | `/api/v1/admin/uploads/{id}` | → 204, отменяет загрузку и удаляет `.part` |

`before` и `after` взаимоисключающи: оба сразу → 400 `invalid_cursor`. `limit` по умолчанию 50, максимум 100, иначе 400 `limit_out_of_range`.

`POST /api/v1/conversations/self` (M18, «Избранное»): беседа `kind='direct'` с `direct_key = "<user_id>:<user_id>"`, один участник. Повторный вызов возвращает ту же беседу (200, без дублей). В ней `unread` всегда 0, `members_count = 1`, `peer.id == текущий пользователь`, `saved: true`; push и `failed` для сообщений не создаются.

**Планируется в M2 (в таблице выше отсутствует):**

- `POST /api/v1/me/avatar` — тело: сырые байты картинки, `Content-Type: image/png` или `image/jpeg`, до 2 МиБ; проверяется и заголовок, и магические байты. `GET /api/v1/users/{id}/avatar` — отдача с `ETag` и кэшем на час. `avatar_url` в ответах — **абсолютный**, собранный из `MM_PUBLIC_URL`: относительный путь в Tauri-вебвью резолвится в `tauri.localhost` и ломает картинку.
- `GET /api/v1/users/search?q=@ник` → `{items:[user_public]}` — только публичные поля: `id`, `username`, `display_name`, `avatar_url`, `online`. Email не отдаётся никогда.
- `POST /api/v1/contact-codes` → `{code, expires_at}` — код из 6 символов Crockford base32, TTL 24 ч.
- `POST /api/v1/contact-codes/{code}/resolve` → `user_public` (без конверта) — лимит 10 попыток/час на IP.
- `PATCH /api/v1/me` `{display_name?, username?}` → 200 `{user}`; ник 3–24, `[a-z0-9_]`, занятый → 409 `username_taken`.

До M2 клиент показывает инициалы, а диалог открывается только по email.

Мутирующие админ-эндпоинты требуют заголовок `X-Confirm-Password` с текущим паролем администратора. Неверный или отсутствующий → 403 `confirm_required`. Окна доверия нет: пароль проверяется на каждом разрушающем запросе.

### Ответы и пересылка

**Ответ.** `reply_to_id` — id сообщения в этой же беседе, доступного отправителю: он участник беседы, сообщение не скрыто у него через `message_hidden` и не удалено для всех (`deleted_at IS NULL`). Иначе → 400 `reply_not_found`.

`reply_to` в объекте сообщения — снимок при выдаче:

```
reply { "id":"01J...", "sender_id":"01J...", "sender_name":"Аня",
        "kind":"text", "excerpt":"первые 120 символов", "has_attachment":false,
        "deleted":false }
```

- `excerpt` — тело, схлопнутые пробелы, обрезка до 120 символов; тело пустое и есть вложения → `excerpt=""`, `has_attachment=true`. Для объектов excerpt типизированный: `Событие: <title>`, `Геоточка: <label|lat, lon>`, `Опрос: <question>`, `Контакт: <display_name>`.
- Оригинал удалён для всех уже после отправки ответа → `excerpt=""`, `deleted=true`; `id` и `sender_name` сохраняются.

**Пересылка.** `forward_ids` — от 1 до 20 id сообщений в порядке выделения. Каждое должно быть доступно отправителю (он участник беседы, сообщение не скрыто у него); удалённое для всех → 400 `forward_not_found`. Одновременно `reply_to_id` и `forward_ids` → 400 `reply_not_allowed`.

На каждый id сервер создаёт сообщение в целевой беседе:

- тело, `kind` и вложения копируются (новые строки `attachments` с тем же `blob_sha`; файл не дублируется, TTL блоба не сбрасывается); объект копируется как есть, голоса опроса не переносятся;
- `forwarded_from` = исходный автор: `source.forwarded_from`, а если его нет — `source.sender_id` (повторная пересылка сохраняет первого автора). В выдаче — `user_public`;
- `forward_batch_id` = один общий ULID на всю пачку; у обычных сообщений `null`;
- `client_id` = `<client_id>#<index>` — повтор запроса не создаёт дублей и возвращает те же сообщения;
- `reply_to` у копии — `null` (цепочка ответов не пересылается);
- ответ `{message, messages}`: `message` — первое, `messages` — вся пачка в порядке `forward_ids`.

M28: перед вставкой сервер проверяет правило `forward` автора каждого исходного сообщения для текущего пользователя (`source.forwarded_from` или `source.sender_id`). Достаточно одного запрета — 403 `forward_denied`, ничего не создаётся. `can_forward` в DTO показывает то же решение клиенту. По умолчанию пересылать можно всем.

Групповая пересылка показывается одним пузырём: клиент группирует подряд идущие сообщения с одинаковым `forward_batch_id` и `sender_id`, внутри — цитата с именем автора по каждому сообщению.

### Сообщения-объекты (M9)

Объект — это `kind` из `event|geo|poll|contact` и JSON-payload. В запросе `POST /conversations/{id}/messages` передаётся `payload` (объект), сервер проверяет его и сериализует в `messages.body`; сырой payload и итоговый JSON не больше 4096 байт. Для `kind="text"` payload запрещён. Вложения разрешены у любого типа, `reply_to_id` и идемпотентность по `client_id` работают как для текста. Системные сообщения (`kind="system"`) по-прежнему создаёт только сервер.

```json
event   { "title":"Встреча", "starts_at":1735700000000, "ends_at":1735703600000|null,
          "location":"Офис"|null, "note":"..."|null }
geo     { "lat":55.75, "lon":37.61, "label":"..."|null }
poll    { "question":"Куда?", "options":["A","B"], "multiple":false }
contact { "user_id":"01J..." }
```

Пределы: `title` 1–128, `question` 1–512, `note`/`label`/`location` ≤512, опций 2–10 по 1–64 символа без дублей; `starts_at > 0`, `ends_at >= starts_at`; `lat` −90…90, `lon` −180…180; `contact.user_id` — ULID существующего неудалённого пользователя. Нарушение → 400 `validation_failed`. Лишние ключи payload отбрасываются, в БД попадает только схема.

`POST /api/v1/messages/{id}/vote` — только участник беседы и только для `kind="poll"`:

- `{"options":[0,2]}` или `{"option_index":0}`; пустой набор, дубли, невалидные индексы и несколько вариантов при `multiple=false` → 400;
- повторный голос заменяет прежний набор (для `multiple=false` — ровно один вариант);
- ответ и WS `message.poll` содержат `poll { votes:[count], total, my_vote:[option_index] }`, где `total` — сумма счётчиков (для `multiple` — число выбранных вариантов).

### Стикеры (M24)

Наборы стикеров личные: `user_id` набора — владелец, чужие наборы, стикеры и их блобы для API неотличимы от несуществующих (404). Набор создаётся с `title` 1–64 символа (после `trim`), `hidden` скрывает его в пикере без удаления. Стикер добавляется по `blob_sha`: блоб должен существовать, быть загружен этим пользователем (`attachments.owner_id`), иметь MIME `image/png` или `image/webp` и размер 1–524288 байт. Дубликат блоба в наборе → 409 `sticker_duplicate`, превышение лимитов → 400 `validation_failed`.

Отправка: `POST /api/v1/conversations/{id}/messages` с `kind="sticker"`, `payload={"sticker_id":"01J..."}`; `body`, `attachment_id(s)` не нужны (вложения с `kind="sticker"` запрещены), `reply_to_id` разрешён. Сервер проверяет, что стикер принадлежит отправителю и ещё не удалён, иначе 404. Сообщение получает `kind="sticker"`, `body=null`, `excerpt="Стикер"`; в DTO `payload.sticker` содержит `{id,blob_sha,url,width,height}` (`url` = `/api/v1/blobs/{sha}`, размеры могут быть `null`). Для доступа получателей к картинке сервер создаёт обычное вложение сообщения (`kind="image"`), поэтому работают существующие ACL `/api/v1/blobs/{sha}` и `/api/v1/thumbs/{sha}` для участников беседы. Пересылка копирует `kind`, `payload` (тот же `id` и блоб) и вложение; unread и push работают как обычно, превью push — «Стикер». Блобы, на которые ссылается стикер, не удаляются по TTL, пока стикер существует.


### События: участие и напоминания (M27)

`POST /api/v1/messages/{id}/attend` — только участник беседы, только `kind="event"`, сообщение не удалено «у всех». Тело `{"status":"going"|"declined"|"none"}`: `none` удаляет голос, иначе upsert в `event_attendees`. Ответ `{ "attendance": { "count": N, "my_status": "going"|"declined"|null } }`, где `count` — число `going`.

После изменения сервер шлёт всем участникам беседы WS `message.event` с персональным `my_status` каждому. В DTO сообщения `kind="event"` поле `attendance` присутствует всегда (`count=0`, `my_status=null`, если голосов нет); у остальных типов — `null`.

Напоминания — фоновый цикл раз в минуту, окно `starts_at` от `now−1мин` до `now+16мин`:

- `soon` — когда до начала осталось не больше 15 минут;
- `start` — в пределах минуты после `starts_at`;
- получатели — только `status="going"`, всё ещё участники беседы, активные аккаунты; push не дублируется и не отправляется замьюченным (mute уважается, упоминаний у события нет);
- дедупликация — `event_reminders(message_id, user_id, kind)`, повторной отправки нет.

### Поиск сообщений (M16)

`GET /api/v1/messages/search` — только `AuthUser`. Параметры:

- `q` — обязателен, после `trim()` 2–100 символов; иначе 400 `validation_failed`. Запрос ищется как фраза: пользовательские кавычки экранируются, спецсимволы FTS5 не исполняются как операторы.
- `conversation_id` — опционально, ULID; фильтр по одной беседе.
- `limit` — по умолчанию 20, допустимо 1–50; иначе 400 `limit_out_of_range`.
- `before` — ULID для пагинации: только `messages.id < before`; невалидный → 400 `invalid_cursor`.

Ищутся только беседы, где пользователь есть в `conversation_members`. Сообщения исключаются, если `kind='system'`, `kind` из `event|geo|poll|contact`, `deleted_at IS NOT NULL` или есть строка `message_hidden` этого пользователя. Чужая или несуществующая `conversation_id` даёт 200 с пустым `items` (поиск не подтверждает существование чужих бесед).

Сортировка — по `messages.id` по убыванию (новые первыми). Ответ:

```json
{ "items": [ { "id":"01J...", "conversation_id":"01J...", "sent_at":1735700000000,
               "sender_id":"01J...", "sender_name":"Аня",
               "snippet":"…текст «совпадение» текст…" } ],
  "has_more": false }
```

`snippet` — окно до 12 слов вокруг первого совпадения фразы, маркеры `«»`, усечение `…`. Индекс `messages_fts` — contentless FTS5 (`body`, `content=''`), текст берётся из `messages.body` через `CAST(body AS TEXT)`; триггеры обновляют индекс на insert/delete/update body. Системные сообщения и объекты в индекс не попадают.

### Внешний вид

```
appearance   { "version":1, "theme":"dark|light|custom",
               "colors":{ "bg":"#0b0e14", "surface":"#151a23", "surface2":"#1d2430",
                          "text":"#e6e9ef", "muted":"#8b93a7", "accent":"#4c8dff",
                          "accentText":"#ffffff", "bubbleOwn":"#24406e",
                          "bubblePeer":"#1b212c" },
               "background":{ "kind":"preset|custom|none", "presetId":"aurora",
                              "blur":0..40, "dim":0..100, "opacity":0..100,
                              "fit":"cover|contain|tile" },
               "font":{ "family":"Segoe UI"|null, "size":12..20 },
               "radius":0..24, "density":"cozy|compact" }
background   { "id":"aurora", "name":"Аврора", "url":"/api/v1/appearance/backgrounds/aurora",
               "kind":"image", "width":1920, "height":1080 }
```

- `colors` — только `#rrggbb`, обязательны все ключи. `background`, `font` — объекты; `font.family=null` — системный шрифт.
- `PUT /api/v1/me/appearance` принимает `{appearance}` (объект), сериализует и хранит на пользователя; тело больше 4 КиБ или неверный формат/цвет/диапазон → 400 `validation_failed`.
- `GET` без сохранённой настройки → `{"appearance":null,"updated_at":0}`.
- Синхронизация между устройствами: последняя запись побеждает. Свой фон (`kind:"custom"`) **не загружается** на сервер — байты лежат только на устройстве (IndexedDB); при отсутствии локального файла клиент показывает фон темы.
- Предустановленные фоны поставляются вместе с сервером и отдаются с `Cache-Control: public, max-age=31536000, immutable` и `ETag`.

### Голосовые (M21)

`kind="audio"` определяется по MIME `audio/*`; допустимы `audio/webm`, `audio/ogg`, `audio/mpeg`, `audio/mp4`, `audio/wav`, `audio/aac`, `audio/flac`. Лимит размера — как у файлов (50 МиБ), превью нет.

`POST /api/v1/uploads/{id}/complete` принимает необязательное тело `{"duration_ms":0..300000,"waveform":[0..100,...]}`. `duration_ms` — 0–300000 мс, `waveform` — до 80 целых чисел 0–100; нарушение → 400 `validation_failed`. Для не-аудио оба поля игнорируются и в БД остаются `NULL`. DTO вложения всегда содержит `duration_ms` и `waveform` (`null` у не-аудио и старых строк).

### GIF

```
gif { "id":"abc123", "title":"cat", "preview_url":"/api/v1/gifs/abc123/preview",
      "width":480, "height":270 }
```

- `GET /api/v1/gifs/search?q=&limit=24` — поиск через Giphy API. Пустой `q` — тренды. `limit` 1–50, иначе 400. Ключ `GIPHY_API_KEY` живёт только на сервере.
- Ответ Giphy кэшируется в памяти на 5 минут по паре `(q,limit)`; ошибка Giphy → 502 `gif_upstream`, ключ не задан → 503 `gif_unavailable`.
- `GET /api/v1/gifs/{id}/preview` — сервер проксирует анимированное превью Giphy (`200w.gif`, при отсутствии — `downsized.gif`/`giphy.gif`), `Content-Type: image/gif`, `Cache-Control: public, max-age=3600`, до 4 МиБ; клиент не ходит на CDN Giphy напрямую.
- `POST /api/v1/gifs` — GIF скачивается по убыванию качества (`downsized.gif` → `200w.gif` → `giphy.gif`, до 8 МиБ), проверяется сигнатура, сохраняется блоб, **превью из первого кадра** и **непривязанное** вложение (`kind:"image"`, `mime:"image/gif"`); ответ `{attachment}`. Дальше клиент отправляет его как обычное вложение. Ответы: 400 `validation_failed` (id), 413 `payload_too_large` (если не влез ни один вариант), 502 `gif_upstream`.
- `id` — только `[A-Za-z0-9]{5,32}`. Лимит загрузок общий, отдельного счётчика нет.
- **Срок жизни GIF — 24 часа с момента сохранения** (`blobs.expires_at`), независимо от обращений. Очистка раз в 15 минут удаляет блоб и превью; вложение становится `expired`. Остальные файлы живут 7 дней от последнего обращения.
- В интерфейсе обязательна подпись «Powered by GIPHY».

### Web Push

```
push_subscription { "endpoint":"https://fcm.googleapis.com/…", "p256dh":"base64url",
                    "auth":"base64url", "ua":"Chrome/…" }
push payload      { "title":"Аня", "body":"привет", "conversation_id":"01J…",
                    "message_id":"01J…", "tag":"conv:01J…" }
```

- `GET /api/v1/push/config` → `{"enabled":true,"public_key":"base64url"|null}`. `enabled=true` только если заданы `MM_VAPID_PUBLIC_KEY` и `MM_VAPID_PRIVATE_KEY`; иначе `enabled=false`, `public_key=null`, а subscribe/test → 503 `push_unavailable`.
- `POST /api/v1/push/subscribe` — upsert по `endpoint`; endpoint только `https://`, до 2048 символов; `p256dh` (65 байт) и `auth` (16 байт) в base64url; `ua` до 200 символов. Повторная подписка обновляет владельца и `ua`. Подписка привязывается к текущей сессии (`session_id`) и её `device_id` для фильтрации уведомлений о входах.
- `POST /api/v1/push/unsubscribe` — удаляет подписку текущего пользователя по endpoint; чужой endpoint не трогается (204 в любом случае).
- `POST /api/v1/push/test` — отправляет payload `{"title":"Mane Messenger","body":"Уведомления работают","tag":"test"}` на все свои подписки; невалидные (404/410) удаляются.
- Отправка при новом сообщении: получателям беседы, у которых нет активного WS-соединения. Payload — автор и превью (текст, «Фото», «Видео», «Вложение», «Событие», «Геоточка», «Опрос», «Контакт», «Переслано»); `tag` = `conv:<id>` — несколько сообщений схлопываются в одно уведомление. Ошибки 404/410 удаляют подписку; после 5 подряд ошибок — тоже.
- Mute: участник с `conversation_members.muted=1` не получает push, кроме случая, когда его упомянули (`@username` в тексте группы). Упоминание важнее mute: `title` = «<автор> упомянул вас», `body` = превью. Упомянутые id отдаются в `message.mentions`.
- Новый вход (M23): после успешного `login` пользователю уходит push `{"title":"Новый вход","body":"<device_name>, <ip>","tag":"login"}` на подписки других сессий/устройств. Если у пользователя не было других активных сессий или нет подписок, уведомление не отправляется. Подписки текущей сессии и текущего `device_id` пропускаются (`push_subscriptions.session_id`/`device_id`); подписки без привязки (созданные до v16) остаются получателями. Ошибки push логируются и не влияют на успех входа. `device_name` отсутствует → «Неизвестное устройство».
- Шифрование — RFC 8291 (`aes128gcm`), авторизация — RFC 8292 (VAPID, ES256, `sub` из `MM_VAPID_SUBJECT`). Ключи VAPID генерируются командой `mm-server vapid` и хранятся только в `.env`.
- Service worker `sw.js` показывает уведомление, только если нет видимого окна клиента; клик открывает/фокусирует приложение на беседе.
- Web Push только в веб-клиенте и PWA; в desktop уведомления нативные.

### Превью ссылок

```
link_preview { "url":"https://youtube.com/watch?v=…", "site_name":"YouTube",
               "title":"…", "description":"…", "image_url":"https://…"|null }
```

- `GET /api/v1/links/preview?url=<https-ссылка>` → 200 `{"preview":link_preview}`; если страница недоступна, не HTML или без метаданных → 204. Невалидная/непубличная ссылка → 400 `validation_failed`.
- Только `http`/`https`. Хост резолвится, приватные/loopback/link-local/multicast адреса запрещены (SSRF). Редиректы — максимум 2, каждый с повторной проверкой адреса.
- Ограничения: таймаут 5 с, тело до 512 КиБ, `Content-Type: text/html`. Извлекаются `og:title`, `og:description`, `og:site_name`, `og:image`, `twitter:*`, `<title>`; относительные `og:image` приводятся к абсолютному.
- Кэш в памяти 1 час (до 256 записей), ключ — нормализованный URL.
- Клиент показывает первую ссылку в сообщении карточкой (сайт, заголовок, описание, картинка), а сами ссылки — акцентным цветом темы и кликабельными. В desktop ссылка открывается системным браузером.

### Конфиденциальность (M28)

По умолчанию всё разрешено. Правила хранятся в `user_privacy.rules` как JSON; отсутствие строки или поля равнозначно `all`. Допустимые значения — `all`, `contacts`, `nobody`.

| Правило | Что ограничивает |
|---|---|
| `messages` | кто может начать со мной новую direct-беседу. Действует только при создании беседы; существующая переписка не блокируется. При `contacts` разрешено, если у сторон уже есть общая direct-беседа. |
| `groups` | кто может добавить меня в группу (`POST /groups` и `POST /conversations/{id}/members`). При `contacts` добавляющий должен иметь со мной общую direct-беседу. |
| `presence` | кто видит `online`/`last_seen` в `user_public` (поиск, код контакта, `peer` беседы, автор сообщения) и WS-кадр `presence`. При запрете сервер отдаёт `online:false`, `last_seen:null` и не рассылает кадр. |
| `invites` | кто может принять мою invite-ссылку (`POST /invites/{code}/accept`). Проверяется создатель ссылки; регистрация по коду не проверяется. |
| `forward` | кому нельзя пересылать мои сообщения. Проверяется автор каждого исходного сообщения (при повторной пересылке — первый автор). |

**Контакт** — пользователь, с которым уже существует direct-беседа (`conversations.kind='direct'` и оба в `conversation_members`). Отдельной адресной книги нет.

**Исключения** — `privacy_exceptions(user_id, subject_id, rule, effect)`, `effect` из `allow|deny`. Исключение перекрывает правило в обе стороны: `deny` при `all` запрещает, `allow` при `nobody`/`contacts` разрешает. Исключения принадлежат только владельцу: другой пользователь не видит и не удаляет их. Себе действие всегда разрешено.

`PATCH /me/privacy` принимает только известные правила и значения (`all|contacts|nobody`), иначе 400 `validation_failed`; поля необязательны, переданные заменяют текущие. `PUT /me/privacy/exceptions/{subject_id}` валидирует `rule`/`effect`, `subject_id` должен существовать, иначе 404 `not_found`; себя в исключения добавлять нельзя (400). `DELETE` идемпотентен и всегда удаляет только своё исключение.

`can_forward` в DTO сообщения вычисляется для текущего пользователя: `false`, если автор сообщения (или первый автор пересылки) запретил пересылку именно ему. В широковещательных WS-кадрах без зрителя поле равно `true`; запрет всё равно проверяется сервером при `forward`.

## 6. Форматы объектов

```json
user         { "id":"01J...", "email":"a@b.c", "display_name":"A", "role":"admin",
               "disabled":false, "deleted_at":null,
               "created_at":1735700000000, "last_seen":1735700000000 }
user_public  { "id":"01J...", "display_name":"Аня", "username":"anya"|null,
               "avatar_url":"http://host/api/v1/users/01J.../avatar"|null,
               "online":false, "last_seen":1735700000000|null }
privacy_exception { "subject_id":"01J...", "display_name":"Аня", "username":"anya"|null,
                    "rule":"messages|groups|presence|invites|forward",
                    "effect":"allow"|"deny" }
conversation { "id":"01J...", "kind":"direct"|"group", "peer":user_public|null,
               "title":"Команда"|null,
               "avatar_url":"/api/v1/conversations/01J.../avatar?v=1735700000000"|null,
               "role":"owner"|"admin"|"member",
               "members_count":2, "last_message":message|null,
               "unread":0, "first_unread_id":"01J..."|null,
               "pinned_message_id":"01J..."|null,
               "pinned_message":message|отсутствует (только `GET /conversations/{id}`; в списке поля нет),

               "muted":false, "saved":false, "updated_at":1735700000000 }
message      { "id":"01J...", "conversation_id":"01J...", "sender_id":"01J...",
               "sender":user_public|null,
               "kind":"text"|"image"|"video"|"audio"|"file"|"system"|"event"|"geo"|"poll"|"contact"|"sticker",
               "body":"hello"|null, "payload":object|null, "poll":poll|null,
               "excerpt":"первые 120 символов", "client_id":"01J...",
               "status":"sent", "sent_at":1735700000000,
               "edited_at":1735700000000|null,
               "delivered_at":null, "read_at":null,
               "failed_at":null, "fail_reason":null,
               "attachment":attachment|null, "attachments":[attachment],
               "reply_to":reply|null, "forwarded_from":user_public|null,
               "forward_batch_id":"01J..."|null, "can_forward":true, "mentions":["01J..."],
               "attendance":attendance|null }
poll         { "votes":[3,1], "total":4, "my_vote":[0] }
attendance   { "count":3, "my_status":"going"|"declined"|null }
// message.kind='sticker': payload = { "sticker": sticker_msg }
sticker_pack { "id":"01J...", "title":"Коты", "hidden":false, "stickers":[sticker] }
sticker      { "id":"01J...", "blob_sha":"…", "url":"/api/v1/blobs/…", "created_at":1735700000000 }
sticker_msg  { "id":"01J...", "blob_sha":"…", "url":"/api/v1/blobs/…",
               "width":512|null, "height":512|null }
group_member { "user":{ "id":"01J...", "display_name":"Аня", "username":"anya"|null,
                        "avatar_url":"/api/v1/users/01J.../avatar"|null },
               "role":"owner"|"admin"|"member" }
reply        { "id":"01J...", "sender_id":"01J...", "sender_name":"Аня",
               "kind":"text", "excerpt":"первые 120 символов", "has_attachment":false }
attachment   { "id":"01J...", "name":"photo.jpg", "mime":"image/jpeg", "size":184320,
               "kind":"image"|"video"|"audio"|"file", "width":1920, "height":1080,
               "duration_ms":null, "waveform":[0,42,100]|null,
               "blob_sha":"…", "thumb":"/api/v1/thumbs/…"|null, "expired":false }
invite       { "code":"ABCDEFGHJKLM", "created_by":"01J...", "created_at":1735700000000,
               "expires_at":1735786400000, "used_by":null, "used_at":null,
               "conversation_id":"01J..."|null }
invite_card  { "valid":true, "used":false, "expires_at":1735786400000,
               "inviter":{ "id":"01J...", "display_name":"Amarok",
                           "username":"amarok", "avatar_url":null } | null,
               "conversation":{ "id":"01J...", "title":"Команда",
                                "members_count":12, "avatar_url":null } | null }
session      { "id":"01J...", "user_id":"01J...", "ua":"Tauri/2", "ip":"203.0.113.5",
               "device_id":"…"|null, "device_name":"Windows · приложение"|null,
               "created_at":1735700000000, "expires_at":1738292000000, "current":false }
stats        { "uptime_sec":3600, "db_size_bytes":1258291, "ws_connections":2,
               "messages_total":42, "users_total":2, "rss_bytes":41943040 }
audit        { "id":17, "actor_id":"01J...", "action":"user.disabled", "result":"ok",
               "target":"01J...", "ip":"203.0.113.5", "at":1735700000000 }
admin_blob   { "sha256":"…", "size":2692176, "mime":"image/png",
               "created_at":1735700000000, "last_access_at":1735700000000,
               "expires_at":1736304800000,
               "attachments":[{"id":"01J…","name":"…","conversation_id":"01J…","message_id":"01J…"}] }
admin_upload { "id":"01J…", "user_id":"01J…", "user_email":"a@b.c", "name":"…",
               "mime":"image/png", "size":2692176, "received":1048576,
               "created_at":1735700000000 }
admin_blob   { "sha256":"…", "size":2692176, "mime":"image/png",
               "created_at":1735700000000, "last_access_at":1735700000000,
               "expires_at":1736304800000,
               "attachments":[{ "id":"01J...", "name":"photo.png", "conversation_id":"01J...", "message_id":"01J..." }] }
admin_upload { "id":"01J...", "user_id":"01J...", "user_email":"a@b.c", "name":"photo.png",
               "size":2692176, "mime":"image/png", "received":1048576, "created_at":1735700000000 }
error        { "error": { "code":"invalid_credentials", "message":"...", "request_id":"..." } }
auth_config  { "registration":"open", "signup_code_required":false, "bootstrap_required":false }
```

`messages_count` добавляется только в элементы `GET /admin/users`. `disabled` и `deleted_at` присутствуют в `user` всегда; клиент не показывает `disabled`, а из `deleted_at != null` выводит пометку «Удалён» рядом с именем.

`user` отдаётся только о себе (`/me`, админка). Всё, что видно другим, — `user_public`: email не покидает сервер никогда. `online` и `last_seen` в `user_public` маскируются правилом `presence` (M28): при запрете — `false` и `null`.

`message.new` приходит и отправителю тоже (эхо): это подтверждает сохранение и даёт `sent_at`. Клиент обязан дедуплицировать по `id`.

`current` в объекте `session` имеет смысл только в `GET /auth/sessions`: `true` у сессии, которой выполнен текущий запрос. В админском списке всегда `false`.

`device_id` и `device_name` в объекте `session` — устройства из M23. При `POST /auth/login` и `/auth/register` клиент передаёт их в теле (`device_id`, `device_name`) или заголовками `X-Device-Id`, `X-Device-Name`; тело приоритетнее заголовков. Оба поля необязательны, до 64 символов, пустые значения считаются отсутствующими. `register` поля принимает и валидирует, но сессию не создаёт — устройство сохраняется при последующем `login`. `device_id` — клиентский UUID/строка, `device_name` — подпись вида «Windows · приложение», «Chrome · веб». `token_hash` в DTO сессии не отдаётся.

`status` — вычисляемое поле для интерфейса, в БД не хранится: `failed` при заполненном `failed_at`, иначе `read`, иначе `delivered`, иначе `sent`. `sending` существует только на клиенте и в API не приходит.

### Удаление сообщений

- `scope="me"` — сообщение скрывается только у текущего пользователя: строка в `message_hidden(message_id, user_id)`. У собеседника остаётся.
- `scope="all"` — доступно только отправителю (или админу): `messages.deleted_at` и `deleted_by` заполняются. В API текст заменяется на `null`, флаг `deleted: true`; в интерфейсе — «Сообщение удалено».
- **Из БД ничего не стирается.** Текст остаётся доступным админке через `/admin/conversations/{id}/messages`; это записано как требование владельца.
- Повторное удаление идемпотентно: 204.

### Удаление беседы

`DELETE /api/v1/conversations/{id}` скрывает беседу у текущего пользователя: строка в `conversation_hidden`. Сообщения не удаляются и остаются доступными собеседнику и админке. Скрытие действует на всех устройствах пользователя, потому что хранится на сервере.

Если в скрытую беседу приходит новое сообщение, она возвращается в список у получателя: строка `conversation_hidden` для него удаляется.

### Паддинг размеров

Без него наблюдатель различает сообщения по длине: «привет» и абзац текста дают разные пакеты.

- Тело дополняется случайными байтами до кратного **4096 байт** (последний бакет — тоже полный).
- Паддинг хранится в `messages.padding` (`BLOB`), в JSON отдаётся полем `padding` (base64). Клиенты его **игнорируют** и не отображают.
- Сумма `len(body) + len(padding)` всегда кратна 4096.
- Паддинг не заменяет TLS и не скрывает тайминги: он убирает только классы размеров.

`/auth/config` — единственный источник правды о регистрации для клиента: `registration` повторяет `MM_REGISTRATION`, `signup_code_required` = задан `MM_SIGNUP_CODE`, `bootstrap_required` = в системе ноль пользователей. Экран регистрации показывает поле кода, если `signup_code_required` или `bootstrap_required`.

`body`: для `kind="text"` — строка UTF-8, для медиа — подпись, для объектов — сериализованный JSON (он же в `payload`), для `system` — служебный текст. `payload` и `poll` заполнены только у объектов: `payload` — распарсенный JSON, `poll` — агрегаты опроса для текущего пользователя (`my_vote=[]`, если он не голосовал). `excerpt` есть у всех неудалённых сообщений.

## 7. WebSocket

`GET /api/v1/stream`, cookie. Невалидная сессия — 401 до апгрейда.

Клиент → сервер: `hello`, `delivered`, `typing`, `ping`, `pong`.
Сервер → клиент: `hello`, `message.new`, `message.edited`, `message.delivered`, `message.read`, `message.failed`, `message.poll`, `message.event`, `conversation.updated`, `presence`, `typing`, `ping`, `pong`.

```json
// клиент → сервер
{"t":"hello","last_seen_id":"01J..."}          // last_seen_id может быть null
{"t":"delivered","ids":["01J...","01J..."]}    // подтверждение получения устройством
{"t":"typing","conversation_id":"01J..."}
{"t":"ping"}   {"t":"pong"}

// сервер → клиент
{"t":"hello","user_id":"01J...","server_time":1735700000000}
{"t":"message.new","message":{...}}
{"t":"message.edited","message":{...}}       // полное сообщение с edited_at
{"t":"message.delivered","conversation_id":"01J...","ids":["01J..."]}
{"t":"message.read","conversation_id":"01J...","up_to":"01J..."}
{"t":"message.failed","conversation_id":"01J...","id":"01J...","reason":"recipient_deleted"}
{"t":"message.poll","id":"01J...","poll":{"votes":[3,1],"total":4,"my_vote":[0]}}
{"t":"message.event","id":"01J...","attendance":{"count":3,"my_status":"going"}}
{"t":"conversation.updated","id":"01J..."}
{"t":"presence","user_id":"01J...","online":true}
{"t":"typing","conversation_id":"01J...","user_id":"01J..."}
{"t":"ping"}   {"t":"pong"}
```

У `ping` и `pong` других полей нет. `message.new` и `message.edited` несут объект `message` из §6 целиком; клиент заменяет текст и `edited_at` у сообщения с тем же `id`, не перезагружая ленту.

`message.poll` приходит всем участникам беседы после каждого голоса; `poll` считается для получателя, поэтому `my_vote` у каждого свой. Клиент обновляет счётчики у сообщения с `id`.

`message.event` приходит всем участникам после каждого голоса за событие; `my_status` персональный, `count` — общий. Клиент обновляет `attendance` у сообщения с `id`.

`conversation.updated` приходит всем участникам при создании группы, добавлении/удалении участника, смене названия и изменении закрепа; клиент перезапрашивает `GET /conversations/{id}` и `GET /conversations/{id}/members`. Системные сообщения приходят обычным `message.new` с `kind='system'`.

`delivered` — единственный способ поставить `delivered_at`: сервер обновляет сообщения и уведомляет отправителя кадром `message.delivered`. Если получатель был офлайн, он досылает `delivered` после догона истории при следующем подключении.

Пинг: обе стороны шлют `ping` каждые 25 с и отвечают `pong`. Нет ни одного кадра 60 с — соединение считается мёртвым, переподключение с backoff 1→2→4→8→16→30 с и jitter ±20%.

Догон после разрыва: клиент отправляет `hello` с последним известным `last_seen_id` и запрашивает пропущенное через `GET …/messages?after=<last_seen_id>`. Сервер не хранит очередь событий.

Ограничения кадра: больше 64 КиБ — закрытие с кодом `1009`; больше 20 кадров в секунду — закрытие с кодом `1008`.

## 8. Данные

ULID строкой (26 символов Crockford base32), время — unix milliseconds `INTEGER` **в UTC**. Часовой пояс клиент не передаёт и не хранит: отображение и разделители дат считаются в локальной зоне устройства.

SQLite: `journal_mode=WAL`, `synchronous=NORMAL`, `busy_timeout=5000`, `foreign_keys=ON`.

```sql
users(id TEXT PK, email TEXT UNIQUE NOT NULL, pass_hash TEXT NOT NULL,
      display_name TEXT NOT NULL, role TEXT NOT NULL DEFAULT 'user',
      disabled INTEGER NOT NULL DEFAULT 0, deleted_at INTEGER,
      reset_token_hash TEXT, reset_expires_at INTEGER,
      created_at INTEGER NOT NULL, last_seen INTEGER)
sessions(id TEXT PK, token_hash BLOB NOT NULL UNIQUE, user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
         created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL, ua TEXT, ip TEXT,
         device_id TEXT, device_name TEXT)
user_privacy(user_id TEXT PK REFERENCES users(id) ON DELETE CASCADE,
             rules TEXT NOT NULL DEFAULT '{}', updated_at INTEGER NOT NULL)
privacy_exceptions(user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                   subject_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                   rule TEXT NOT NULL, effect TEXT NOT NULL CHECK (effect IN ('allow','deny')),
                   PRIMARY KEY(user_id, subject_id, rule))
conversations(id TEXT PK, kind TEXT NOT NULL DEFAULT 'direct', direct_key TEXT UNIQUE,
              title TEXT, avatar_updated_at INTEGER,
              pinned_message_id TEXT,
              created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL)
conversation_members(conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                     user_id TEXT NOT NULL REFERENCES users(id),
                     last_read_id TEXT, role TEXT NOT NULL DEFAULT 'member',
                     muted INTEGER NOT NULL DEFAULT 0,
                     PRIMARY KEY(conversation_id, user_id))
messages(id TEXT PK, conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
         sender_id TEXT NOT NULL REFERENCES users(id), kind TEXT NOT NULL,
         body BLOB NOT NULL, client_id TEXT NOT NULL UNIQUE,
         sent_at INTEGER NOT NULL, delivered_at INTEGER, read_at INTEGER,
         failed_at INTEGER, fail_reason TEXT,
         deleted_at INTEGER, deleted_by TEXT,
         reply_to_id TEXT REFERENCES messages(id),
         forwarded_from TEXT REFERENCES users(id),
         forward_batch_id TEXT,
         padding BLOB, edited_at INTEGER)
messages_fts USING fts5(body, content='')  -- rowid = messages.rowid; только текст
invites(code TEXT PK, created_by TEXT REFERENCES users(id), created_at INTEGER NOT NULL,
        expires_at INTEGER, used_by TEXT REFERENCES users(id), used_at INTEGER,
        conversation_id TEXT REFERENCES conversations(id))
audit_log(id INTEGER PK AUTOINCREMENT, actor_id TEXT, action TEXT NOT NULL,
          result TEXT NOT NULL DEFAULT 'ok', target TEXT, ip TEXT, at INTEGER NOT NULL)
message_hidden(message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
               user_id TEXT NOT NULL REFERENCES users(id),
               hidden_at INTEGER NOT NULL, PRIMARY KEY(message_id, user_id))
poll_votes(message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
           user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           option_index INTEGER NOT NULL, created_at INTEGER NOT NULL,
           PRIMARY KEY(message_id, user_id, option_index))
conversation_hidden(conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                    user_id TEXT NOT NULL REFERENCES users(id),
                    hidden_at INTEGER NOT NULL, PRIMARY KEY(conversation_id, user_id))
user_settings(user_id TEXT PK REFERENCES users(id) ON DELETE CASCADE,
              appearance TEXT NOT NULL, updated_at INTEGER NOT NULL)
push_subscriptions(id TEXT PK, user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                   endpoint TEXT NOT NULL UNIQUE, p256dh TEXT NOT NULL, auth TEXT NOT NULL,
                   ua TEXT, created_at INTEGER NOT NULL, last_success_at INTEGER,
                   fail_count INTEGER NOT NULL DEFAULT 0, session_id TEXT, device_id TEXT)
blobs(sha256 TEXT PK, size INTEGER NOT NULL, mime TEXT NOT NULL,
      created_at INTEGER NOT NULL, last_access_at INTEGER NOT NULL, expires_at INTEGER)
thumbs(sha256 TEXT PK, size INTEGER NOT NULL, width INTEGER NOT NULL,
       height INTEGER NOT NULL, created_at INTEGER NOT NULL)
attachments(id TEXT PK, message_id TEXT NULL REFERENCES messages(id) ON DELETE CASCADE,
            owner_id TEXT NOT NULL REFERENCES users(id),
            blob_sha TEXT NOT NULL REFERENCES blobs(sha256),
            name TEXT NOT NULL, mime TEXT NOT NULL, size INTEGER NOT NULL,
            kind TEXT NOT NULL CHECK (kind IN ('image','video','file','audio')),
            width INTEGER, height INTEGER, duration_ms INTEGER, waveform TEXT,
            created_at INTEGER NOT NULL)
event_attendees(message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                status TEXT NOT NULL CHECK (status IN ('going','declined')),
                created_at INTEGER NOT NULL, PRIMARY KEY(message_id, user_id))
event_reminders(message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                kind TEXT NOT NULL CHECK (kind IN ('soon','start')),
                sent_at INTEGER NOT NULL, PRIMARY KEY(message_id, user_id, kind))
uploads(id TEXT PK, user_id TEXT NOT NULL, size INTEGER NOT NULL, mime TEXT NOT NULL,
        received INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL)
sticker_packs(id TEXT PK, user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
              title TEXT NOT NULL, hidden INTEGER NOT NULL DEFAULT 0,
              created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL)
stickers(id TEXT PK, pack_id TEXT NOT NULL REFERENCES sticker_packs(id) ON DELETE CASCADE,
         blob_sha TEXT NOT NULL, created_at INTEGER NOT NULL,
         sort_order INTEGER NOT NULL DEFAULT 0)
```

`conversations.direct_key` — два `user_id` в лексикографическом порядке, склеенные через `:`; `NULL` для групп. `UNIQUE` гарантирует один диалог на пару даже при одновременном `POST /conversations` от обоих участников.

Обязательные индексы: `messages(conversation_id, id DESC)`, `messages(sender_id)`, `sessions(token_hash)`, `sessions(user_id)`, `conversation_members(user_id)`, `poll_votes(message_id, option_index)`, `poll_votes(user_id, message_id)`, `event_attendees(message_id, status)`, `event_attendees(user_id, message_id)`, `event_reminders(user_id, message_id)`, `sticker_packs(user_id)`, `stickers(pack_id)`, `audit_log(at DESC)`.

`poll_votes` — голос участника в опросе. `option_index` валидируется кодом по `messages.body.options`; повторный голос удаляет прежние строки пользователя и вставляет новый набор. При пересылке опроса создаётся новый `messages.id`, поэтому голоса не переносятся.

`attachments.waveform` — JSON-массив целых 0–100 (до 80 значений) только у `kind='audio'`; у остальных `NULL`. `event_attendees` — голос участия (`going`/`declined`), отсутствие строки означает `none`; пересылка события голоса не переносит. `event_reminders` — журнал отправленных push-напоминаний: строка появляется при первой отправке и блокирует повторы.

Политика хранения: автоудаления нет. `audit_log` не чистится. Очистка только вручную.

### Action-коды аудита

Единственный список. В спецификациях — только ссылка сюда, без пересказа. Формат `<объект>.<прошедшее время>`.

| `action` | Когда пишется |
|---|---|
| `user.registered` | успешная регистрация |
| `user.disabled` | админ отключил аккаунт |
| `user.enabled` | админ включил аккаунт |
| `user.deleted` | аккаунт помечен удалённым |
| `user.password_reset` | пароль изменён: через админку, по токену или самим пользователем |
| `invite.created` | инвайт создан |
| `invite.used` | инвайт применён при регистрации |
| `session.revoked` | сессия отозвана админом или выходом |
| `auth.login_succeeded` | успешный вход |
| `auth.login_failed` | неудачный вход |
| `auth.logout` | явный выход пользователя |
| `auth.reset_requested` | CLI выдал токен сброса |
| `auth.reset_completed` | пароль сменён по токену |
| `admin.forbidden` | обращение к админ-API без прав |
| `admin.confirm_failed` | неверный или отсутствующий `X-Confirm-Password` |

`result`: `ok` — выполнено; `denied` — запрещено правилами (нет прав, последний админ, самоотключение); `failed` — не выполнено по иной причине (неверный пароль подтверждения, конфликт). `auth.login_failed` пишется с `result='failed'`.

## 9. Аутентификация

| Параметр | Значение |
|---|---|
| Хеш пароля | Argon2id, m=65536 КиБ, t=3, p=1, salt 16 байт, PHC-строка |
| Пароль | 10–128 символов, без требований к составу |
| Токен сессии | 32 случайных байта (CSPRNG), в БД — SHA-256, в cookie — base64url без padding |
| Cookie | `mm_session`, `HttpOnly`, `SameSite=Lax`, `Path=/`, `Max-Age=2592000`, `Secure` при `MM_COOKIE_SECURE=true` |
| Продление | скользящее, `expires_at` сдвигается не чаще раза в 24 ч |
| Лимит входа | 5 попыток / 15 мин на пару `IP+email` → 429 `too_many_attempts` + `Retry-After` |
| Общий лимит | 300 запросов / мин на сессию → 429 `rate_limited` + `Retry-After` |
| Лимит регистрации | 5 попыток / час на IP → 429 `rate_limited` + `Retry-After` |
| Лимит сброса пароля | 5 попыток / час на IP → 429 `rate_limited` + `Retry-After` |
| CSRF | `SameSite=Lax` + `X-Requested-With: mm` |
| Подтверждение | `X-Confirm-Password` на разрушающих админ-запросах |
| Режим регистрации | `MM_REGISTRATION`: `open` \| `invite` \| `closed` |
| Код для знакомых | `MM_SIGNUP_CODE`; если задан, поле `code` в регистрации обязательно |
| Инвайт (режим `invite`) | 12 символов Crockford base32, одноразовый, срок 7 дней |
| Стартовый инвайт | `MM_INVITE`, требуется, пока в системе нет ни одного пользователя; затем режим задаёт `MM_REGISTRATION` |
| Сброс пароля | CLI `mm-server reset-password <email>` печатает **код из 8 цифр**; применяется `POST /auth/reset-password`; TTL 15 мин, одноразовый, отзывает все сессии; попытки ограничены по IP |
| Смена своего пароля | `POST /auth/password` с текущим паролем; отзывает все сессии, кроме текущей |
| Отключение | `disabled=1` → 403 `account_disabled`, сессии удаляются |
| Удаление | `deleted_at` заполняется → 403 `account_deleted`, сессии удаляются, данные сохраняются |

Argon2id требует 64 МиБ на проверку. Одновременных проверок не более двух (семафор), иначе на 1-ядерном VPS с `MemoryMax` будет OOM.

## 10. Статусы сообщений

| `status` | Кто ставит | Когда |
|---|---|---|
| `sending` | клиент | сообщение в очереди, в API не приходит |
| `sent` | сервер | запись сохранена, `sent_at` заполнен |
| `delivered` | устройство получателя | пришёл кадр `delivered`, `delivered_at` заполнен |
| `read` | получатель | открыл беседу, `read_at` заполнен |
| `failed` | сервер | получатель удалён или отключён на момент отправки: `failed_at` и `fail_reason` (`recipient_deleted` \| `recipient_disabled`) |

`failed` ставится сервером, а не выводится из отсутствия `delivered_at`: иначе старое непрочитанное сообщение выглядело бы недоставленным. Клиентская ошибка отправки (сеть, `413`) живёт только в outbox и в БД сервера не попадает.

Приоритет отображения: `failed` → `read` → `delivered` → `sent`.

Идемпотентность: `client_id` генерирует клиент (ULID), `UNIQUE` в БД. Повторный POST возвращает существующее сообщение с кодом **200** и не создаёт дубль.

`POST /conversations/{id}/read` с `up_to` ставит `last_read_id` и заполняет `read_at` у всех сообщений собеседника с `id <= up_to`, у которых `read_at IS NULL`. Повторный вызов не откатывает время назад.

### Группы

- Создание: `POST /api/v1/groups`, `title` 1–64 символа, `member_ids` 1–49 уникальных id кроме создателя, всего не больше 50 участников. Создатель получает роль `owner`, остальные — `member`. Ответ 201 `{conversation}`; всем участникам уходит `conversation.updated`.
- Беседа группы: `kind='group'`, `title`, `peer=null`, `role` — роль текущего пользователя, `members_count` — число участников. Direct-беседы не изменились: `kind='direct'`, `peer` заполнен, `title=null`, `role='member'`.
- Роли: `owner` — один на группу; `admin` и `member`. Добавлять и удалять участников и менять название могут `owner` и `admin`. `admin` снимает только `member`; снять `admin` или `owner` может только `owner`. Рядовой участник может выйти сам.
- Выход: участник удаляет себя через `DELETE /conversations/{id}/members/{user_id}`. `owner` не может выйти, пока в группе есть другие (`409 owner_cannot_leave`); передача владения в MVP не поддерживается. Когда уходит последний участник, беседа удаляется целиком.
- Удаление участника `owner`/`admin`: `DELETE /conversations/{id}/members/{user_id}`; удалённый сразу получает 404 на беседу.
- Название: `PATCH /conversations/{id}` `{title}` → 204, только группа и только `owner`/`admin`.
- Аватар группы: `PUT /conversations/{id}/avatar` сырыми байтами (`Content-Type: image/png|jpeg|webp`, ≤ 2 МиБ, проверка магических байтов) → 200 `{conversation}`; только группа и `owner`/`admin`. `DELETE .../avatar` → 204 и `avatar_updated_at=NULL`. В DTO группы `avatar_url` = `/api/v1/conversations/{id}/avatar?v=<avatar_updated_at>`; у direct всегда `null`. После смены/удаления всем участникам уходит `conversation.updated`. `GET .../avatar` публичный (как аватары пользователей: `<img>` в Tauri без cookie), отдаёт `ETag` и `Cache-Control: public, max-age=3600`; файл хранится в `avatars/group-{id}-{version}.{ext}` — старые версии не удаляются сразу, чистка по TTL вручную.
- Системные сообщения: сервер создаёт `kind='system'` («X создал группу», «X добавил Y», «X покинул группу», «X удалил Y», «X сменил название»). Их нельзя отправить, переслать или удалить через API. В непрочитанные они не входят.
- Непрочитанные группы: `COUNT(*)` сообщений с `id > last_read_id` участника, `sender_id <> user_id`, `kind <> 'system'`, без удалённых и скрытых. `POST /read` двигает `last_read_id` только текущего участника, `read_at` у группы не меняется. У direct правило прежнее — по `read_at`.
- Новый участник получает `last_read_id` на последнее сообщение группы: старая история не попадает в `unread`.

### Приглашения

- Direct-код создаёт `POST /api/v1/invites`; он одноразовый и живёт 7 дней. `POST /api/v1/invites/{code}/accept` принимает его существующим пользователем: создаёт или находит direct-беседу между `created_by` и текущим пользователем, ставит `used_by`/`used_at`. Повторный accept тем же пользователем идемпотентно возвращает ту же беседу; чужой или использованный код → `400 invalid_invite`.
- Групповая ссылка создаётся `POST /api/v1/conversations/{id}/invites` только для `kind='group'` и только `owner`/`admin` (member → `403 forbidden`, direct → `400 validation_failed`). TTL 7 дней, активных ссылок на группу не больше 10. Ответ 201 `{invite:{code,url,expires_at}}`, `conversation_id` в `invites` заполнен.
- Групповой код многоразовый до истечения срока: `used_by`/`used_at` не заполняются. Accept добавляет пользователя с ролью `member`, ставит `last_read_id` на последнее сообщение (старая история не попадает в `unread`), создаёт системное сообщение «X вступил по ссылке» и рассылает `message.new` и `conversation.updated`. Повторный accept идемпотентен; при 50 участниках → `409 group_full`.
- Регистрация по групповому коду сразу добавляет нового пользователя в группу (роль `member`, `last_read_id`, системное сообщение) и не создаёт direct-беседу; код остаётся активным. Регистрация по direct-коду по-прежнему гасит его.
- Публичная карточка `GET /api/v1/invites/{code}` содержит `conversation` (`{id,title,members_count,avatar_url}`) для групповой ссылки и `null` для direct; email и список участников не раскрываются.

## 11. Ошибки

| Код | HTTP | Когда |
|---|---|---|
| `validation_failed` | 400 | поле отсутствует, пустое, вне лимитов, или не совпадает (`confirm_email`) |
| `invalid_invite` | 400 | код неверный, просрочен, использован |
| `invalid_token` | 400 | токен сброса пароля неверен, просрочен или уже использован |
| `invalid_cursor` | 400 | `before` и `after` одновременно или мусор вместо ULID |
| `limit_out_of_range` | 400 | `limit` вне 1–100 |
| `payload_too_large` | 413 | тело запроса больше 64 КиБ |
| `invalid_credentials` | 401 | только вход: нет такого email или неверный пароль |
| `invalid_password` | 400 | смена пароля: текущий пароль неверен |
| `unauthenticated` | 401 | нет cookie, сессия истекла или отозвана |
| `forbidden` | 403 | нет прав, нет `X-Requested-With`, чужой Origin, запрет правила конфиденциальности (`messages`/`groups`/`invites`) |
| `forward_denied` | 403 | автор исходного сообщения запретил пересылку этому пользователю (правило `forward`) |
| `confirm_required` | 403 | нет или неверен `X-Confirm-Password` |
| `account_disabled` | 403 | `disabled=1` |
| `account_deleted` | 403 | `deleted_at` заполнен |
| `registration_closed` | 403 | `MM_REGISTRATION=closed` |
| `invalid_signup_code` | 403 | задан `MM_SIGNUP_CODE`, а поле `code` не совпало |
| `not_found` | 404 | объекта нет или он не принадлежит пользователю |
| `blob_expired` | 410 | файл удалён по TTL, метаданные остались |
| `storage_full` | 507 | на сервере не осталось места под блобы |
| `email_taken` | 409 | регистрация на занятый email |
| `owner_cannot_leave` | 409 | владелец группы пытается выйти, пока в ней есть другие участники |
| `group_full` | 409 | группа уже содержит 50 участников |
| `sticker_duplicate` | 409 | такой блоб уже есть в наборе стикеров |
| `too_many_attempts` | 429 | лимит входа, с `Retry-After` |
| `rate_limited` | 429 | общий лимит, с `Retry-After` |
| `internal` | 500 | непредвиденная ошибка, детали только в лог |

`request_id` присутствует всегда и совпадает с полем лога.

## 12. Дизайн-токены

| Токен | Тёмная (по умолчанию) | Светлая |
|---|---|---|
| `--bg` | `#0b0c0f` | `#f6f7f9` |
| `--surface` | `#121418` | `#ffffff` |
| `--surface-2` | `#181b21` | `#eef1f6` |
| `--border` | `#242830` | `#dde2ea` |
| `--text` | `#e8eaed` | `#14181f` |
| `--muted` | `#8a919e` | `#5c6673` |
| `--accent` | `#5b8cff` | `#2f6fed` |
| `--danger` | `#e5484d` | `#d13438` |
| `--warning` | `#d29922` | `#9a6700` |
| `--success` | `#3fb950` | `#1a7f37` |
| Радиус | `10px` карточки `12px` | то же |
| Шрифт | Inter, 14px / 1.45 | то же |
| Окно | 1100×720 по умолчанию, изменяемого размера, минимум 720×480 | то же |
| Рейка вкладок | `64px`, три вкладки: Чаты, Настройки, Профиль | то же |
| Список чатов | `280px`; `240px` при ширине окна меньше `1000px` | то же |
| Переходы | `120ms` | то же |
| Тема | тёмная по умолчанию, переключается в настройках | — |

`Enter` — отправить, `Shift+Enter` — перенос. Запрещены градиенты, размытие, тени на всех компонентах, больше одного акцентного цвета.

Навигация: вертикальная рейка `64px` с тремя вкладками (Чаты, Настройки, Профиль). Вкладка «Чаты» содержит список диалогов `280px` и полотно; «Настройки» и «Профиль» занимают область списка и полотна. Окно изменяемого размера, размер и позиция запоминаются между запусками.

## 13. Переменные окружения

Сервер:

| Имя | Назначение | Дефолт |
|---|---|---|
| `MM_DB` | путь к SQLite | `/data/mm.db` |
| `MM_BIND` | адрес прослушивания | `0.0.0.0:8080` |
| `MM_PUBLIC_URL` | внешний адрес, origin для WS и ссылок | `http://localhost:8081` |
| `MM_INVITE` | bootstrap-инвайт первого аккаунта | обязательна, пока нет пользователей |
| `MM_LOG` | фильтр `tracing` | `info` |
| `MM_LOG_FORMAT` | `pretty` или `json` | `pretty` |
| `MM_COOKIE_SECURE` | флаг `Secure` у cookie | `false` |
| `MM_TRUST_PROXY` | читать `X-Forwarded-For` | `false` |
| `MM_STATIC_DIR` | каталог собранного SPA; не задан — статика выключена | не задан |
| `MM_REGISTRATION` | режим регистрации | `open` |
| `MM_SIGNUP_CODE` | общий код для знакомых | не задан |
| `MM_VAPID_PUBLIC_KEY` | публичный VAPID-ключ (base64url) | не задан |
| `MM_VAPID_PRIVATE_KEY` | приватный VAPID-ключ (base64url) | не задан |
| `MM_VAPID_SUBJECT` | контакт для VAPID, `mailto:` | `mailto:admin@localhost` |

Клиент:

| Имя | Назначение | Дефолт |
|---|---|---|
| `MM_SERVER_URL` | адрес сервера, вшивается при сборке, меняется в настройках | `http://localhost:8081` |

CLI:

| Имя | Назначение | Дефолт |
|---|---|---|
| `MM_SERVER_URL` | адрес сервера | `http://localhost:8081` |
| `MM_TOKEN` | токен сессии, если не используется файл | не задан |
| `MM_CONFIRM_PASSWORD` | пароль для `X-Confirm-Password` в админ-командах | не задан |

## 14. Лимиты

| Что | Предел |
|---|---|
| `email` | 254 символа |
| `display_name` | 1–64 символа |
| `title` группы | 1–64 символа |
| участники группы | 1–50 включая создателя |
| `password` | 10–128 символов |
| `text` сообщение | 4096 байт UTF-8 |
| HTTP-тело запроса | 64 КиБ |
| Фрейм WebSocket | 64 КиБ, частота 20/с |
| Файл | 50 МБ, картинка 10 МБ, чанк 4 МиБ |
| Стикер | 512 КБ, PNG/WebP |
| Наборы стикеров | 50 наборов × 120 стикеров |
| `title` набора стикеров | 1–64 символа |
| Диск под блобы | 5 ГБ; TTL 7 дней от последнего обращения |

## 15. Этапы

| Этап | Статус | Результат |
|---|---|---|
| M0 | закрыт | каркас, `/healthz`, `/readyz`, окно Tauri, крейты `mm-api` и `mm-cli`, CI |
| M1 | закрыт | регистрация, Argon2id, сессии, вход, сброс пароля, `mm-cli login/me` |
| M2 | закрыт | 1:1 чат, WS, четыре статуса, кэш, аватары, поиск по нику, коды приглашения |
| M3 | закрыт | админка: users, sessions, stats, audit, `mm-cli admin` |
| M4 | — | закрытие долгов: обновление по фокусу, `unread`, сжатие аватара, `delivered` в БД, история, IPC-тест |
| M5 | — | файлы и медиа: картинки, видео, документы, TTL 7 дней, локальный кэш |
| M6 | — | публикация: cloudflared или DuckDNS + Caddy |
| M7 | — | упаковка Windows: `.msi`, трей, автозапуск, тосты, deep links |

Длительность в днях не оценивается: с параллельными агентами этапы занимают часы.

## 16. Чего в MVP нет

- E2E: сервер читает текст. Заявлено явно, не маскируется словом «шифрование».
- Восстановления пароля через почту: SMTP не подключён, только CLI и админка.
- Мультидевайса, групп, файлов, звонков, веб-клиента для переписки, мобильных платформ.
- Автообновления клиента.

## 17. CLI

Бинарь `mm-cli` — крейт `mm-cli` поверх `mm-api`. Тот же HTTP-клиент, что у Tauri-ядра: отдельной реализации протокола нет.

- Аутентификация: `--token`, `MM_TOKEN`, либо файл сессии `%APPDATA%\ManeMessenger\cli-session.json` с правами только для владельца.
- Вывод: человекочитаемый по умолчанию; `--json` — `{"ok":true,"data":…}` или `{"ok":false,"error":{"code":"…","message":"…"}}`.
- Коды выхода: `0` успех, `1` ошибка, `2` неверные аргументы, `3` не аутентифицирован, `4` нет прав, `5` не найдено, `6` лимит, `7` сеть.
- `--wait delivered|read --timeout <сек>` — дождаться статуса без ручного опроса. Нужно агентам и тестам.
- `mm-cli watch --json` — NDJSON-поток событий `message.new`, `message.delivered`, `message.read`, `message.failed`.
- Админ-команды требуют `--confirm-password` или `MM_CONFIRM_PASSWORD`, значение уходит в `X-Confirm-Password`.

Команды: `config`, `register`, `login`, `logout`, `me`, `conv ls|open`, `send`, `history`, `read`, `watch`, `admin users|disable|enable|delete|reset-password|sessions|revoke|invites|stats|audit`.

Полный контракт — [[SPEC-CLI|CLI]].
