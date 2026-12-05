---
title: Push (FCM)
type: planning
status: draft
tags: [android, push, fcm, planning]
created: 2026-12-05
updated: 2026-12-05
---

# Push (FCM)

Решение 2026-12-05: для Android используем **Firebase Cloud Messaging**.
UnifiedPush/ntfy и foreground-service отклонены: нужен предсказуемый фон
на HONOR/MagicOS без второго приложения и постоянного уведомления.

Релиз с push — **1.3.0**, отдельно от 1.2.x. Сервер получает контракт **v19**.

## 1. Что должно получиться

- сообщение приходит при **закрытом или убитом** приложении;
- в уведомлении видны отправитель и текст;
- нажатие открывает нужный чат;
- mute и упоминания работают как сейчас;
- несколько устройств одного аккаунта;
- logout/отзыв сессии удаляет устройство;
- текст сообщения не уходит в Google: FCM передаёт только ID, текст
  забирается с нашего сервера.

Ограничение Android: после **принудительной остановки** приложения
(«Остановить» в настройках) FCM не доставляет до следующего запуска. Это
поведение системы, не баг.

## 2. Схема

```
новое сообщение
      │
      ▼
сервер ── data-only FCM {conversation_id, message_id} ──► Google
      │                                                   │
      │                                                   ▼
      │                                        FCM-сервис Android
      │                                                   │
      │                        GET /push/notifications/{id}
      │                        Authorization: Push <device-token>
      ▼                                                   │
   текст, отправитель, unread ◄───────────────────────────┘
                                                          │
                                                          ▼
                                              локальное уведомление
```

Почему data-only, а не notification-payload:

- Google видит только `conversation_id` и `message_id`;
- текст, имя и превью остаются на нашем сервере;
- приложение само строит уведомление с нашим стилем и иконкой.

## 3. Сервер

### 3.1. Миграция v19

`push_devices`:

| Поле | Смысл |
|---|---|
| `id` | ULID |
| `user_id` | владелец |
| `device_id` | id устройства из M23 |
| `platform` | `android` |
| `fcm_token` | токен FCM |
| `push_token_hash` | хеш device push token |
| `app_version` | версия APK |
| `created_at`, `last_seen` | время |
| `last_error` | последняя ошибка FCM |

Уникальность: `(user_id, device_id)`, индекс по `fcm_token`.
Старые записи с невалидным токеном удаляются.

### 3.2. Endpoints

- `POST /api/v1/push/devices`
  ```json
  { "device_id": "...", "fcm_token": "...", "platform": "android", "app_version": "1.3.0" }
  ```
  Ответ: `{ "push_token": "<32 bytes base64url>" }`.
  `push_token` генерируется сервером, хранится только хешем; клиент сохраняет
  его в Android Keystore/защищённых SharedPreferences. По нему Kotlin-сервис
  читает текст уведомления.
- `DELETE /api/v1/push/devices/{device_id}` — logout, смена аккаунта, отзыв.
- `GET /api/v1/push/notifications/{message_id}`
  Заголовок `Authorization: Push <push_token>`.
  Ответ: `{ "title": "...", "body": "...", "conversation_id": "...",
  "unread": 1, "avatar_url": null }`.
  Доступ только к беседе этого устройства; удалённое/прочитанное сообщение
  возвращает 404.
- Существующие `/api/v1/push/config`, `/push/subscribe` (Web Push) не трогаем.

### 3.3. Отправка

При создании сообщения, после коммита:

1. Получатели — участники беседы, кроме автора.
2. Применить mute: без упоминания push не отправлять.
3. Для каждого устройства получателя — FCM data-only:
   ```json
   {
     "message": {
       "token": "<fcm>",
       "data": { "type": "message", "conversation_id": "...", "message_id": "..." },
       "android": { "priority": "high", "ttl": "3600s", "collapse_key": "conv:<id>" }
     }
   }
   ```
4. OAuth2 access token для HTTP v1 через service account, scope
   `https://www.googleapis.com/auth/firebase.messaging`; кешировать ~50 минут.
5. Ошибки `UNREGISTERED`, `INVALID_ARGUMENT`, `SENDER_ID_MISMATCH` — удалить
   запись устройства.
6. Отправка асинхронная, bounded-очередь, ретраи с backoff, без блокировки
   вставки сообщения.
7. Логи: без текста, FCM-токена и push-token.

### 3.4. Конфиг

`.env` на VPS, не в git:

```
MM_FCM_ENABLED=true
MM_FCM_PROJECT_ID=...
MM_FCM_SERVICE_ACCOUNT=/run/secrets/fcm-service-account.json
```

Файл service account монтируется в контейнер read-only. Если FCM выключен,
сервер работает как раньше, Android push не регистрируется.

## 4. Android

### 4.1. Gradle

- плагин `com.google.gms.google-services`;
- Firebase BoM и `firebase-messaging`;
- `google-services.json` кладётся в `gen/android/app/google-services.json`,
  в git не коммитится;
- сервис `ManeFirebaseMessagingService`:
  - `onNewToken` — сохранить FCM-токен;
  - `onMessageReceived` — если приложение на экране, не показывать дубль;
    иначе прочитать `push_token`, запросить текст, показать уведомление.

### 4.2. Регистрация

- После входа: взять FCM-токен, вызвать `POST /push/devices`, сохранить
  выданный `push_token` в защищённом хранилище.
- При обновлении FCM-токена — обновить на сервере при следующем запуске
  (и/или фоновым запросом, если есть сессия).
- Logout/смена аккаунта — `DELETE /push/devices/{device_id}`, очистить
  локальные токены.
- Разрешение `POST_NOTIFICATIONS` уже есть; запрашивается при включении
  уведомлений.

### 4.3. Уведомление

- канал `messages`, importance default/high по настройке;
- маленькая иконка `ic_notification` (уже сделана);
- заголовок — имя отправителя/беседы, тело — превью;
- `PendingIntent` с `conversation_id` и `message_id`;
- нажатие: MainActivity → JS-событие → `chats.select(id)`;
- несколько сообщений одной беседы — группировка, badge = unread;
- foreground: уведомление не показывать, сообщение приходит по WS.

## 5. Что нужно сделать в Google

Понадобится Google-аккаунт владельца проекта. Play Console, платный план и
публикация в Google Play **не нужны**. FCM работает для APK с GitHub, если
на телефоне есть Google Play Services.

### 5.1. Firebase

1. Открыть <https://console.firebase.google.com/>.
2. **Add project** → имя `Mane Messenger` (можно отключить Google Analytics).
3. В проекте: **Project settings → Your apps → Add app → Android**.
4. Package name: `com.amarokmane.manemessenger` (release).
   Для debug-сборки при необходимости добавить второе приложение
   `com.amarokmane.manemessenger.debug`.
5. Скачать `google-services.json` (для каждого package).
6. Положить локально:
   `C:\Users\Amarok\Documents\Mane\firebase\google-services.json`
   и, если нужен debug, `google-services.debug.json`.

### 5.2. Service account для сервера

1. Открыть <https://console.cloud.google.com/> и выбрать тот же проект.
2. **APIs & Services → Library** → включить **Firebase Cloud Messaging API**.
3. **IAM & Admin → Service Accounts → Create service account**:
   - имя `mane-fcm`;
   - роль **Firebase Cloud Messaging API Admin** (минимум для отправки).
4. Создать ключ **JSON** и скачать:
   `C:\Users\Amarok\Documents\Mane\firebase\fcm-service-account.json`.
5. Этот файл попадёт только на VPS в `/opt/mane-messenger/secrets/`,
   в git и чат не добавлять.

### 5.3. Секреты GitHub

Только для сборки APK:

| Secret | Значение |
|---|---|
| `GOOGLE_SERVICES_JSON_BASE64` | base64 от `google-services.json` |

Base64:

```powershell
[Convert]::ToBase64String([IO.File]::ReadAllBytes('C:\Users\Amarok\Documents\Mane\firebase\google-services.json'))
```

Service account в GitHub Actions не нужен: его использует только сервер на VPS.

### 5.4. Что прислать мне

- Project ID из Firebase (вида `mane-messenger-xxxxx`);
- подтверждение, что `google-services.json` и ключ service account лежат по
  указанным путям;
- нужен ли отдельный debug-package `.debug` (для тестов FCM на debug-сборке).

Сами JSON-файлы в чат не вставляй.

## 6. Порядок работ M33

1. Google/Firebase: проект, Android app, service account.
2. Сервер: миграция v19, таблица, endpoints, FCM-клиент, тесты.
3. Android: Gradle, FCM-сервис, регистрация устройства, чтение уведомления.
4. Уведомления: канал, иконка, группировка, клик в чат.
5. CI: `google-services.json` из секрета, сборка APK.
6. Деплой сервера с FCM-конфигом.
7. Тест: foreground, background, killed, Doze, Wi-Fi/LTE, mute, mention,
   logout, несколько устройств.
8. Релиз **1.3.0**.

## 7. Тесты и критерии

- [ ] FCM-токен регистрируется после входа.
- [ ] Текст и отправитель видны в уведомлении.
- [ ] Нажатие открывает нужный чат.
- [ ] Приложение закрыто — уведомление приходит.
- [ ] Mute подавляет push, упоминание — нет.
- [ ] Несколько устройств получают независимо.
- [ ] Logout и отзыв сессии удаляют устройство.
- [ ] Невалидный FCM-токен удаляется на сервере.
- [ ] В Google уходит только `conversation_id`/`message_id`, без текста.
- [ ] HONOR: уведомление приходит после сна и при выгруженном приложении
      (кроме принудительной остановки).
- [ ] Сервер без FCM-конфига работает как раньше.

## 8. Не входит

- iOS.
- Web Push для Android WebView: его там нет.
- Ответ на сообщение прямо из уведомления.
- Звонки.
- E2E-шифрование.
- Google Play и Play Console.

## 9. Риски

| Риск | Мера |
|---|---|
| Force-stop блокирует FCM | документировать; не считать багом |
| HONOR усыпляет приложение | FCM high priority; проверить на устройстве |
| Утечка service account | только VPS secret, не git/чат; ротация при инциденте |
| Google видит метаданные | data-only, только ID; текст на своём сервере |
| Дубли уведомлений | foreground → WS, FCM только в фоне; дедуп по message_id |
| Неверный package в Firebase | release и debug — отдельные Android apps |
| Старый APK без FCM | сервер просто не имеет токена; push не шлётся |
