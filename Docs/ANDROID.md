---
title: Android
type: planning
status: draft
tags: [android, planning, mobile, tauri]
created: 2026-12-05
updated: 2026-12-05
---

# Android

План отдельной Android-версии Mane Messenger: APK, который ставится с GitHub,
обновляется оттуда же и работает с тем же сервером и тем же интерфейсом, что
desktop и web.

Сроки в днях не оцениваются. Этап закрывается только по критериям приёмки.
Пока этап не пройден, следующий не начинается.

**Статус:** M29–M32 закрыты; M31 — 1.2.3. Следующий этап — M33:
FCM push, план в [[PUSH|Push (FCM)]].

## 1. Решения

| Решение | Значение |
|---|---|
| Стек | Tauri 2 mobile: Svelte 5 UI + существующее Rust-ядро `client/src-tauri` |
| Не Capacitor и не PWA | веб-клиент в браузере живёт на same-origin и cookie; переносить его в WebView без Rust — значит открывать CORS и cookie для `tauri.localhost` |
| Интерфейс | тот же, без отдельной Android-вёрстки; адаптив уже есть |
| «Нативно» | APK, Android Keystore, уведомления, SAF, deep links, установка обновлений |
| Устройство | HONOR X8b (LLY-LX1), Android 14, API 34, `arm64-v8a`, WebView 158 |
| Эмулятор | не нужен; тесты на телефоне |
| Push | в 1.2.0 нет; отдельный этап M33 и релиз 1.3.0 |
| Доставка | GitHub Releases, sideload; Play Store не используем |
| Обновления | своя проверка `android.json` + установка APK через системный установщик |
| Версия | одна на desktop, сервер и Android |
| E2E | не делаем; сервер и админ читают текст |
| Контракт | для M29–M32 сервер не меняется; push в M33 добавит контракт v19 |

## 2. Архитектура

```
Svelte UI
   │  invoke / events
   ▼
Rust-ядро (client/src-tauri)
   ├── HTTPS + WSS → сервер
   ├── SQLite-кэш
   ├── Keystore (токен)
   ├── SAF / MediaStore (файлы)
   ├── notifications
   └── APK-обновление
```

Ключевое: на Android `hasTauriBridge()` возвращает `true`, поэтому UI идёт через
Rust-команды, а не через `web-transport.ts`. Это сохраняет Bearer-токен, кэш и
WS вне WebView и не требует CORS.

Платформенный слой:

- **Пути** — `app.path().app_data_dir()`, `app_local_data_dir()`,
  `app_cache_dir()` вместо `%APPDATA%`, `%LOCALAPPDATA%`, `%TEMP%`.
- **Токен** — `TokenStore`: desktop `keyring`, Android Keystore (AES-GCM) через
  небольшой Kotlin-плагин. Токен не лежит в открытом виде.
- **Десктопные плагины** — `single-instance`, `autostart`, `updater`, `process`,
  tray и feature `tray-icon` только под `cfg(desktop)`.
- **Файлы** — `rfd` и `open` только desktop; на Android SAF/MediaStore и
  `tauri-plugin-opener`.
- **Backup** — `android:allowBackup="false"`, чтобы SQLite-кэш и токен не уходили
  в облачный бэкап.
- **Cleartext** — запрещён в release; только HTTPS.

## 3. Окружение

Уже установлено на этой машине:

| Компонент | Версия/путь |
|---|---|
| JDK | Temurin 17.0.21.1, `E:\Android\jdk-17` |
| Android SDK | `E:\Android\Sdk` |
| Platform | 35 и 36 |
| Build-Tools | 35.0.0 и 36.0.0 |
| NDK | 27.0.12077973 |
| platform-tools | 37.0.3 |
| Rust | 1.100.1 |
| Rust-таргеты | `aarch64-linux-android`, `armv7-linux-androideabi`, `x86_64-linux-android`, `i686-linux-android` |
| Gradle-кэш | `E:\Android\gradle` |
| Keystore (папка) | `C:\Users\Amarok\Documents\Mane\keys\` |
| Helper | `E:\Android\android-env.ps1` |

Переменные окружения прописаны на уровне пользователя. В текущем процессе
OpenCode они не видны, поэтому перед сборкой:

```powershell
. E:\Android\android-env.ps1
```

`java` в PATH может оставаться Oracle Java 8: системная запись идёт раньше
пользовательской. Gradle и Tauri используют `JAVA_HOME`, поэтому сборка Android
идёт на JDK 17.

Телефон: `adb devices` → `A9FQ6R4611000206 device`, HONOR LLY-LX1, Android 14,
`arm64-v8a`, WebView 158.0.8127.46, 41 ГБ свободно.

## 4. Этапы

### M29. Каркас и порт ядра

**Цель:** APK запускается на телефоне, входит в аккаунт и показывает чаты.

Задачи:

- [x] `npm run tauri android init`, `client/src-tauri/gen/android` в git.
- [x] `tauri.conf.json`: `bundle.android.minSdkVersion = 26`;
      `targetSdk`/`compileSdk` в `gen/android/app/build.gradle.kts` — 36 и 37.
- [x] `identifier` не менять: `com.amarokmane.manemessenger`;
      debug-суффикс `.debug` оставить.
- [x] Target-зависимости: `keyring`, `rfd`, `open`,
      `tauri-plugin-single-instance`, `tauri-plugin-autostart`,
      `tauri-plugin-updater`, `tauri-plugin-process` — только desktop.
- [x] `tauri` без feature `tray-icon` на Android.
- [x] `settings.rs`, `store.rs`, `files.rs`: пути через `AppHandle`.
- [x] `auth.rs`: `TokenStore`, desktop — keyring, Android — Keystore-плагин.
- [x] `lib.rs`, `tray.rs`, `commands.rs`: `cfg(desktop)`/`cfg(mobile)`,
      `get_webview_window` не вызывать на mobile.
- [x] `open_url` на Android — `tauri-plugin-opener`, не `open::that`.
- [x] Собрать debug APK, поставить через `adb install -r`.

**Критерии:**

- [x] APK ставится и запускается без краша.
- [x] Вход проходит, токен переживает перезапуск приложения.
- [x] Logout очищает токен и локальные данные.
- [x] Список чатов и открытие переписки работают с VPS.
- [x] WS подключается, текст отправляется и приходит.
- [x] Desktop-сборка, `cargo fmt/clippy/test` и `svelte-check` остаются зелёными.

**Статус:** сделано 2026-12-05. Дополнительно: статус-бар с `safe-area`,
запрет браузерного меню, миграция токена в Android Keystore.

### M30. Паритет переписки и медиа

**Цель:** на телефоне работают те же сценарии, что на desktop.

Задачи:

- [x] Выбор файлов: `<input type=file>` в WebView; wry отдаёт `File`
      напрямую, без копирования `content://`.
- [x] Фото «Сжать / Оригинал», документы, лимит 50 МБ, sha256, прогресс.
- [x] Видео: отправка, встроенный и полноэкранный просмотр.
      Альбомы — отдельный прогон.
- [x] Голосовые: `getUserMedia` + `MediaRecorder`, `RECORD_AUDIO` и
      `MODIFY_AUDIO_SETTINGS`; Kotlin-рекордер не понадобился.
- [x] Просмотр медиа, свой плеер голосовых, pinch-zoom и панорамирование.
- [ ] Стикеры и редактор — отдельный прогон.
- [x] Скачивание в «Загрузки» через MediaStore, открытие через FileProvider.
- [x] SQLite-кэш на Android, миграции, очистка при logout.
- [ ] Переключение Wi-Fi ↔ LTE, reconnect WS, возврат из фона.

**Критерии:**

- [x] Фото, видео, документ и голосовое проходят телефон ↔ desktop.
- [ ] Стикер — отдельный прогон.
- [ ] Отказ в микрофоне даёт понятную ошибку, а не краш.
- [x] Скачанный файл открывается другим приложением.
- [x] Кэш переживает перезапуск и очищается при logout.
- [ ] Нет ANR и падений при длинной истории и альбомах.

**Статус:** M30 закрыт по основным сценариям. Исправлено по ходу: CSP
`blob:` для превью и голосовых, asset-scope для Android-кэша,
`MODIFY_AUDIO_SETTINGS`, мост MediaStore/FileProvider, сохранение из
просмотрщика, pinch-zoom, свой видеоплеер. Остались стикеры, альбомы и
сетевые переходы.

### M31. Нативный UX

**Цель:** приложением удобно пользоваться без мыши и без десктопных артефактов.

Задачи:

- [x] Back: закрыть поповер → выйти из чата → выйти из списка → свернуть
      приложение, а не убивать процесс.
- [x] Своя иконка приложения (adaptive, круглая, все плотности).
- [x] Свой видеоплеер вместо браузерного `controls` (M30).
- [x] Полный экран видео: landscape, скрытые системные бары, Back выходит
      из fullscreen и возвращает портрет.
- [x] Edge-to-edge, `safe-area-inset`, статус-бар и навигационная панель.
- [x] Клавиатура: `adjustResize`, композер не уезжает под неё.
- [x] Deep links `mane://invite/<code>`; проверено
      `adb shell am start -a android.intent.action.VIEW -d "mane://invite/CODE"`.
- [ ] HTTPS App Links (`https://mane-messanger.duckdns.org/invite/...`) —
      опционально; нужен `assetlinks.json` с SHA-256 подписи.
- [x] Уведомления: разрешение `POST_NOTIFICATIONS`, канал, системный показ.
      Клик открывает приложение; переход в чат — в M33 с push.
- [x] Настройки: скрыт «Автозапуск», Android-раздел обновлений; имя устройства
      в сессиях.
- [x] Lifecycle: на возврате — обновление списка и reconnect при offline.
- [x] Разрешения: микрофон и уведомления запрашиваются по действию.

**Критерии:**

- [x] Back не выходит из приложения из открытого чата.
- [x] Клавиатура не перекрывает поле ввода.
- [x] Deep link открывает приглашение.
- [x] Уведомление появляется и открывает приложение.
- [x] В настройках нет автозапуска и десктопного обновления.
- [ ] Поворот экрана и темы не ломают вёрстку.

**Статус:** M31 закрыт 2026-12-05 (release 1.2.3). Переход из уведомления
сразу в чат остаётся в M33 вместе с фоновым push.

### M32. Подпись, CI и обновления

**Цель:** release APK ставится с GitHub, обновляется из приложения, данные
сохраняются. Закрывает релиз **1.2.0**.

Задачи:

- [x] Сгенерировать release-keystore один раз:
      `keytool -genkeypair -v -keystore mane-release.jks -alias mane -keyalg RSA -keysize 4096 -validity 10000`.
      Пароли — в менеджер паролей, keystore — в
      `C:\Users\Amarok\Documents\Mane\keys\` и офлайн-бэкап.
- [x] Gradle signing config из env, без `keystore.properties` в git.
- [x] `versionCode` — формула Tauri по умолчанию:
      `major*1_000_000 + minor*1_000 + patch`; 1.2.0 → `1_002_000`.
      `autoIncrementVersionCode` не включать: версия должна совпадать с тегом.
- [x] CI-job `android` после релизной job: JDK 17, SDK 37, NDK 27,
      Rust-таргеты, keystore из секретов.
- [x] Ассеты релиза: `ManeMessenger_<version>_android.apk` и `android.json`.
- [x] Rust: проверка манифеста, сравнение `versionCode`, скачивание, проверка
      sha256 и размера.
- [x] Kotlin: `REQUEST_INSTALL_PACKAGES`, FileProvider,
      `Intent.ACTION_VIEW`; подпись APK проверяет Android.
- [x] UI: баннер «Доступно обновление», прогресс, ошибка, кнопка «Установить».
- [x] Автопроверка на Android без автоустановки.
- [x] Бета-канал: stable — `releases/latest/download/android.json`;
      beta — GitHub API с prerelease и максимальным `versionCode`.
      Переключатель в настройках, URL вручную не вводится.
- [ ] Обновить `README`, `Docs/OPERATIONS.md`, `Docs/SECURITY.md`.

Манифест:

```json
{
  "version": "1.2.0",
  "versionCode": 1002000,
  "url": "https://github.com/Amarokmane/mane-messenger/releases/download/v1.2.0/ManeMessenger_1.2.0_android.apk",
  "sha256": "…",
  "size": 38213457,
  "notes": "Что изменилось"
}
```

**Критерии:**

- [ ] Release APK 1.2.0 ставится на телефон с GitHub.
- [ ] Prerelease 1.2.1-rc.1 виден в бета-канале, скачивается и ставится.
- [ ] После обновления вход, токен, кэш и переписка сохраняются.
- [ ] Битая sha256, чужой пакет и другая подпись отклоняются.
- [ ] Downgrade блокируется Android.
- [ ] Desktop-обновление и `latest.json` не затронуты.
- [ ] Keystore и пароли восстановимы из бэкапа.
- [ ] Релиз 1.2.0 опубликован, сервер не требует деплоя.

**Статус:** механизм, подпись и CI готовы; осталось добавить GitHub Secrets
(`ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`,
`ANDROID_KEY_PASSWORD`), поднять версию и выпустить 1.2.0.

### M33. Фоновый push

**Цель:** уведомления приходят при закрытом приложении. Отдельный релиз
**1.3.0**.

**Решение 2026-12-05: FCM (Firebase Cloud Messaging).** UnifiedPush/ntfy и
foreground-service отклонены. Подробный план, схема, инструкция по Google и
секретам — [[PUSH|Push (FCM)]].

Коротко:

- FCM data-only передаёт только `conversation_id`/`message_id`;
- текст забирается с нашего сервера по device push token;
- Google Play и Play Console не нужны, достаточно APK + Play Services.

Задачи:

- [ ] Google: Firebase project, Android package, `google-services.json`,
      service account `Firebase Cloud Messaging API Admin`.
- [ ] Сервер: `push_devices`, endpoints регистрации/удаления/чтения превью,
      FCM HTTP v1, OAuth2, mute/упоминания, очистка невалидных токенов.
- [ ] Контракт v19.
- [ ] Android: Firebase Messaging, `onNewToken`, `onMessageReceived`,
      device push token, системное уведомление, deep link в чат, дедупликация.
- [ ] CI: `GOOGLE_SERVICES_JSON_BASE64`, сборка APK с `google-services.json`.
- [ ] Проверить killed app, Doze, несколько устройств, отзыв сессии.

**Критерии:**

- [ ] При закрытом приложении уведомление приходит.
- [ ] Клик открывает нужный чат.
- [ ] Mute подавляет push, упоминание — нет.
- [ ] Повторных уведомлений нет.
- [ ] Logout и отзыв сессии удаляют устройство.
- [ ] В Google не уходит текст сообщения.
- [ ] Сервер задеплоен, релиз 1.3.0 опубликован.

## 5. Версии и релизы

- M29–M32 → **1.2.0**.
- M33 → **1.3.0**.
- Тег = `package.json` = `tauri.conf.json` = `Cargo.toml` = тег образа.
- Android `versionName` берётся из `tauri.conf.json`; `versionCode` — из версии.
- Релизы не выпускаются после каждой задачи: пакет собирается целиком.

Порядок релиза 1.2.0:

1. Поднять версию, обновить документацию.
2. `cargo fmt --all -- --check`, `cargo clippy`, `cargo test`,
   `svelte-check`, `npm run build`, `cargo check` в `client/src-tauri`.
3. Тег, push; CI собирает desktop и Android.
4. Проверить ассеты и `android.json`.
5. Поставить release APK на телефон, проверить обновление с 1.2.0 на 1.2.1-rc.
6. Сервер не деплоить: M29–M32 его не меняют.

## 6. Обновления: детали

1. При запуске и возврате в приложение Rust читает `android.json`.
2. Сравнивает `versionCode` с текущим; stable — только стабильные релизы,
   beta — включая prerelease.
3. Скачивает APK в кэш, показывает прогресс.
4. Проверяет размер и sha256.
5. Проверяет package name и сертификат подписи APK.
6. Если неизвестные источники запрещены — открывает настройки разрешения.
7. Запускает системный установщик через FileProvider.
8. Android показывает подтверждение; тихой установки вне Play нет.

Ограничения:

- установщик всегда требует действия пользователя;
- после установки приложение закрывается, пользователь открывает его сам;
- откат версии невозможен, только выпуск версии выше;
- потеря keystore = невозможность обновления, только удаление и установка заново.

## 7. Тестирование

Эмулятор не используем. Основное устройство — HONOR X8b.

| Что | Как |
|---|---|
| Установка | `adb install -r`, `adb logcat` |
| WebView-отладка | debug-сборка + `chrome://inspect` |
| UI | поворот, темы, клавиатура, safe-area |
| Переписка | телефон + desktop/веб, два аккаунта |
| Медиа | фото (сжатие/оригинал), видео, документ, голос, стикер |
| Сеть | Wi-Fi ↔ LTE, фон/возврат, reconnect WS |
| Разрешения | отказ от микрофона и уведомлений |
| Обновление | release 1.2.0 → prerelease 1.2.1 в бета-канале |
| Регрессия | desktop и сервер не сломаны |

Отдельно проверить:

- длинную историю и альбомы — нет ANR;
- 50 МБ файл — без OOM;
- logout — токен, кэш и файлы очищены;
- сессии в настройках показывают Android-устройство и отзываются.

## 8. Безопасность

- Токен — Android Keystore, не открытый файл и не `localStorage`.
- SQLite-кэш не шифруется, как и на desktop; защита — шифрование диска
  устройства.
- `allowBackup=false`.
- Release APK подписан постоянным ключом; Android проверяет подпись при
  установке.
- Манифест обновления и APK — только HTTPS GitHub; sha256 и подпись
  проверяются.
- Не добавляем CORS и cookie-сессии для Android: ядро ходит как native-клиент.
- Push (M33) добавляет хранение device-токена на сервере; токен не логировать.

## 9. Ограничения 1.2.0

- Нет фонового push: уведомления работают, пока процесс жив; Android может
  заморозить WebView.
- Нет тихого обновления: системный установщик всегда спрашивает.
- Нет tray, автозапуска и нескольких окон.
- Файлы — через SAF/MediaStore, не произвольные пути.
- Нет Play Store, AAB и автоматических обновлений через магазин.
- Нет звонков и E2E.

## 10. Риски

| Риск | Мера |
|---|---|
| Микрофон в WebView не работает | проверить в M29–M30; fallback — нативный рекордер |
| `content://` вместо пути | копирование в кэш через Kotlin-мост |
| Back и insets на MagicOS | отдельный Kotlin-хук, тест на реальном телефоне |
| Потеря keystore | офлайн-бэкап и менеджер паролей; проверить восстановление |
| Агрессивная экономия батареи HONOR | тест фона; в 1.2.0 ограничение задокументировано, решается push в 1.3.0 |
| Старый WebView у других пользователей | `minSdk 26`, проверка версии; у текущего телефона 158 |
| Расхождение версий | CI-проверка тега и всех манифестов |

## 11. Не входит

- iOS.
- Play Store, F-Droid, AAB.
- CORS и cookie-сессия для Android.
- Web Push в WebView.
- Фоновая служба с постоянным уведомлением.
- Шифрование локальной БД.
- Изменения E2E-модели.

## 12. Definition of Done для 1.2.0

- [ ] APK ставится с GitHub на чистый телефон.
- [ ] Вход, чаты, текст, медиа, голосовые, стикеры и просмотр медиа работают.
- [ ] Back, insets, клавиатура, deep links и уведомления в порядке.
- [ ] Обновление 1.2.0 → 1.2.1-rc проходит, данные сохраняются.
- [ ] Desktop 1.2.0 и сервер не сломаны.
- [ ] CI собирает и подписывает APK, публикует `android.json`.
- [ ] `README`, `Docs/OPERATIONS.md`, `Docs/SECURITY.md` обновлены.
- [ ] Keystore и пароли восстановимы.
- [ ] Ограничения версии описаны пользователю.

## 13. Открытые вопросы

- Провайдер push для M33: UnifiedPush/ntfy или FCM.
- Нужны ли HTTPS App Links помимо `mane://`.
- Нужен ли share target (отправка файла из другого приложения в Mane).
- Показывать ли бета-канал обычным пользователям или только в DevMenu.

## 14. Связанные документы

- [[CONTRACT|Контракт]] — API и схема; Android использует те же endpoints.
- [[SECURITY|Безопасность]] — модель угроз и ограничения.
- [[OPERATIONS|Эксплуатация]] — сборка, подпись, keystore, релизы.
- [[ROADMAP|План этапов]] — M0–M28; Android вынесен в отдельный документ.
