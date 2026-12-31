# OpenWave — локальная диагностика: логи, debug-режим и баг-репорты

Версия: **0.2.9-beta.4** (versionCode `20904`), applicationId `app.openwave.player`.
Документ описывает локальный логгер Desktop/Android, простой debug-режим на телефоне и
генератор баг-репортов. Ничего не отправляется в сеть автоматически: все данные остаются на
устройстве, пока пользователь сам не сохранит/не экспортирует отчёт.

## Где лежат логи

| Платформа | Файл | Формат | Ротация |
|---|---|---|---|
| Desktop | `<data_dir>/logs/openwave.log` (`%APPDATA%\OpenWave\logs\openwave.log`; в тестах — `OPENWAVE_DATA_DIR\logs\openwave.log`) | JSON Lines, UTF-8 | 2 МиБ, до 3 резервных копий `openwave.log.1..3` |
| Android (Rust) | `/data/user/0/app.openwave.player/files/OpenWave/logs/openwave.log` | JSON Lines, UTF-8 | 2 МиБ, до 3 резервных копий `openwave.log.1..3` |
| Android (Kotlin) | `.../files/OpenWave/logs/android.log` + logcat с тегом `OpenWave` | текст, UTC ISO-время | 1 МиБ, до 3 резервных копий `android.log.1..3`; буферизованная запись (сброс раз в ~1 с / 16 КиБ и сразу для WARN/ERROR) |

Строка Rust-лога:

```json
{"time":"2026-12-30T21:15:30.458Z","ts":1798665330458,"level":"INFO","target":"sync_host","msg":"pair_request","data":{"peer":"192.168.1.25:53644","device_name":"samsung SM-M225FV","platform":"android","app_version":"0.2.8-beta.2","device_id":"…"}}
```

Поля: `time` (UTC ISO), `ts` (мс Unix), `level` (`DEBUG`/`INFO`/`WARN`/`ERROR`), `target`
(подсистема), `msg` (событие), `data` (объект или `null`).

Kotlin пишет в `android.log` строки вида `2026-12-30T21:15:30.458Z [INFO] playback: command load`
и дублирует их в logcat (`adb logcat -s OpenWave:V`).

### Секреты и приватность

В логи и баг-репорты **не попадают**:

- токены синхронизации и медиа-сервера, QR-полезная нагрузка (`openwave-sync://…`), содержимое
  буфера обмена;
- аудиофайлы, обложки, тексты треков (логируются только счётчики/размеры/ID);
- имена Wi-Fi сетей и IP-адрес телефона (в сводке сети только `online`/`wifi`/`metered`).

Для синхронизации логируются `host`, `port`, `sid_len`, `packet_id`, наличие токена
(`media_token_present: true/false`) и коды ошибок (`sync.error.*`), но не сами секреты.
В `sync_host` пишутся `peer` (IP:port клиента), `device_id`, `device_name`, `platform`,
`app_version`.

## Что пишется в лог

- `app`: `backend_init` (версия, commit, ОС, arch, data_dir), `backend_ready`,
  `desktop_launch`/`mobile_launch`; crash/panic по-прежнему пишется в `crash.log` и дублируется
  в `openwave.log` через `logging::error_data`.
- `sync_host`: `host_starting` (размеры коллекции, сети), `host_ready` (host/port/размер пакета),
  `server_stopped`, `peer_denied`, `pair_request`, `pair_waiting_confirmation`,
  `pair_confirmed`/`pair_rejected`/`pair_repeat`, `package_request`/`package_delivered`/`not_paired`,
  `ack_request`, `media manifest/chunk` (в debug-режиме — `chunk_served`), `ui_confirm/deny/cancel`.
- `sync_client`: `request_send` (debug), `pair_start`, `pair_ok`, SAS mismatch, `package_received`,
  `package_retry`, ошибки транспорта/HTTP/расшифровки, `ack_sent`.
- `sync_ui`: `sync_begin` (host/port/sid_len), `pair_failed`, `fetch_package_failed`,
  `preview_ready` (счётчики нового/обновлённого), `apply_start`, `apply_backup_written`,
  `apply_done` (итоговые счётчики, `ack_ok`), `apply_ack_failed`; `host_event_*`.
- `media_client`: `manifest_ok`/`manifest_failed`, `download_start` (resume offset/size/ext),
  `download_complete`, рестарт при изменении файла, HTTP-попытки и статусы (debug/warn).
- `media`: `server_started`, `manifest_served`, `chunk_served` (debug), `chunk_not_found`,
  `peer_denied`, `crypto_rejected`, `server_not_started`.
- `sync_state`: `state_loaded` (presence flags), `save_failed` (реальная OS-ошибка).
- `pc_download`: `plan_enqueued`, `job_state`, `job_error`, `download_start/meta/checkpoint/restart`,
  `space_preflight` (debug), `batch_relink_start/done`, `batch_add_local_failed`,
  `network_changed`, `service_start_blocked_background`, `app_foreground`, `engine_halt`, `boot`,
  `notification_action`.
- `player`: `event_worker_started`, `media_key_worker_started` (сырые tokio-задачи на
  backend-runtime, стартуют до Dioxus), `event_deliver` (`kind`, `foreground`, `generation`;
  JNI-вход `nativeOnEngineEvent`/`nativeOnMediaKey`), `event_consumed` (`kind`, `foreground`,
  `route=ui|background`; цикл потребителя), `load_start`, `load_resolved`, `load_failed`
  (`elapsed_ms`, `error`), `state_playing`, `state_paused`, `ended` (включая `sleep_timer`),
  `advance` (`auto`, `action`), `media_key_apply` (`foreground`),
  `event_dropped_no_runtime`/`media_key_dropped_no_runtime` (событие/ключ пришёл до старта
  raw-worker'а), `event_dropped_ui_dead` (foreground-потребитель отсутствует/мёртв после
  ремоунта PlayerRoot — событие применено inline, не потеряно; UI-канал перепривязывается
  свежим `bind`). Критичные строки (`event_deliver/event_consumed` для state/media-key,
  `load_*`, `advance`, `ended`, `media_key_apply`) зеркалируются в Kotlin `DiagLog`/logcat
  через `platformCall("diagLog")`, поэтому цепочка фонового перехода видна в
  `adb logcat -s OpenWave` даже на release-сборке; `time`/`viz` не зеркалируются.
- `android_bridge`: `network_state`, `app_foreground_callback`, `app_background_callback`,
  `download_service_blocked_callback`, `download_notification_action`, `free_space_parse_failed`.
- `wipe`: `wipe_done`.
- `diagnostics`: `bug_report_saved`, `bug_report_exported`/`bug_report_not_exported`,
  `debug_mode_changed`.
- Kotlin (`android.log`/logcat): `activity` (`onCreate/onStart/onResume/onPause/onStop/onDestroy/
  onNewIntent`), `network` (callback и смена состояния), `host` (`platformCall` — кроме
  высокочастотных `downloadService`/`freeSpace`/`appState`/`logPcDownload`/`diagLog`,
  `save_file_ok/cancelled/failed`), `download` (сервис, foreground, старт/блокировка C7,
  WifiLock/WakeLock acquire/release с причиной, состояния, действия из уведомления),
  `playback` (команды `load/play/pause/stop/...`, `is_playing`, `playback_state`, `player_error`,
  `transition_lock_acquire/release`, `visualizer_start/release`, `app_foreground/background`),
  `player` (зеркало критичных Rust-событий: `event_deliver/event_consumed`, `load_*`, `advance`,
  `ended`, `media_key_apply`).
  Записи `android.log` буферизуются и не вытесняют Rust-лог: в баг-репорте у каждого источника
  своя квота 128 КиБ.

## Debug-режим на телефоне

**Настройки → Диагностика**:

- переключатель **«Подробный (debug) лог»** — хранится в `logs/debug-mode` (`1`/`0`).
  В Beta подробный лог включён по умолчанию; переключатель позволяет отключить `DEBUG`-события
  (HTTP-попытки, offset'ы чанков, `space_preflight`, `request_send` и т. п.).
- отображается путь к `openwave.log`.

## Как записать баг-репорт на телефоне

1. Открыть **Настройки → Диагностика**.
2. В поле **«Баг-репорт / жалоба»** коротко описать, что делали и что пошло не так.
3. Нажать **«Сохранить баг-репорт»**.
4. Отчёт создаётся локально в `<data_dir>/bug-reports/openwave-bug-<UTC>.txt`, после чего
   открывается системный SAF-диалог «Сохранить как». Можно выбрать папку (например `Music/OpenWave`
   или `Download`) и сохранить файл туда; после успешной записи временная копия в `bug-reports/`
   удаляется. При отмене или ошибке SAF локальная копия остаётся, а UI показывает её путь.
5. Текст жалобы очищается, внизу показывается последний путь/тост.

Содержимое отчёта:

- `App`: версия, versionCode и commit сборки;
- `Platform`: ОС, arch, data_dir, язык; на Android — `deviceInfo` (Android/имя устройства/SDK),
  `network` (`online/wifi/metered`), `free_bytes`, `app_state` (Activity на переднем плане,
  активность playback/download сервисов, их состояние, `wake_lock`/`wifi_lock`/
  `transition_*_lock`, visualizer, `play_when_ready`/`playback_state`, очередь загрузок — без
  токенов и путей); на Desktop — `COMPUTERNAME`;
- `Library`: количество плейлистов, лайков, истории, локальных файлов, `remote_local`, relink;
- `Sync`: наличие/статус `device_id`, `last_sync_ms`, `last_packet_id`, число применённых пакетов,
  `media_token_present`, `media_server` (host:port);
- `PC downloads`: `wifi_only`, список задач (state/bytes/total_size/attempts/error/title);
- `Online downloads`: число файлов и байт в `downloads/*.audio`;
- `Complaint`: текст пользователя;
- `Crash log (tail)`: последние 16 КиБ `crash.log`;
- `Logs (tail)`: два независимых хвоста по 128 КиБ: `--- openwave.log ---` (Rust, включая
  ротации `.1..3`) и `--- android.log ---` (Kotlin, включая `.1..3`); переполненный Kotlin-лог
  не может вытеснить Rust-события.

Отчёт можно передать разработчику вручную (файл/мессенджер). Автоотправки нет.

## Desktop

На Desktop логи пишутся автоматически в `logs/openwave.log` рядом с данными приложения
(`%APPDATA%\OpenWave` или `OPENWAVE_DATA_DIR`). В **Настройки → Диагностика** доступны тот же
переключатель подробного лога и запись баг-репорта (создаётся в `bug-reports/`, есть кнопка
«Открыть папку отчётов»).

## Диагностика сбоев синхронизации

По логам видно, на каком этапе оборвалась связь:

- На телефоне нет `sync_begin` → проблема с QR/вставкой ссылки (`qr_or_link_invalid`).
- `sync_begin` есть, `pair_start` есть, но `pair_failed` с `sync.error.timeout`, а на ПК в
  `openwave.log` **нет** `pair_request` → TCP-соединение телефон→ПК не дошло. Типичные причины:
  брандмауэр Windows (сеть помечена как Public, входящие по умолчанию запрещены), разные
  Wi-Fi/подсети или изоляция клиентов AP. Нужно разрешить OpenWave в брандмауэре Windows для
  частных/общественных сетей либо переключить сеть на Частную; проверить, что оба устройства в
  одной сети.
- `pair_request` есть, но `pair_failed` с `sync.error.rejected`/`crypto` → несовпадение кода/устаревший
  QR (`pair_expired_or_denied` на ПК) или повреждённые данные.
- `pair_ok` есть, но `fetch_package_failed`/`package_revision_mismatch` → обрыв при передаче
  пакета (большой пакет, таймаут, повтор).
- `preview_ready` есть, а `apply_failed`/`apply_store_read_only` → ошибка записи на телефоне
  (нет места/read-only хранилище).
- Медиа-ошибки после sync: `media_client manifest_failed`/`http_attempt_failed` с
  `sync.error.timeout` → PC-медиа-сервер (`port 41239`) недоступен по сети (тот же брандмауэр).

### Подтверждённый случай на тестовом ПК (2026-12-30)

На тестовом ПК (Windows, сеть `Public`, брандмауэр с `DefaultInboundAction=NotConfigured` и без
правила для `openwave.exe`) синхронизация по LAN IP зависла на `pair_start` и завершилась
`sync.error.timeout`; на ПК не было ни одного `pair_request`. `nc 192.168.1.10:<port>` с телефона
дал таймаут, тогда как порт на ПК слушал `0.0.0.0:<port>`. Тот же релизный APK через
`adb reverse tcp:<port> tcp:<port>` и ссылку с `h=127.0.0.1` прошёл полностью:
`pair_request → pair_confirmed → package_delivered → pair_ok → preview_ready → apply_start →
apply_done (ack_ok=true)`. В баг-репорте телефона после этого:
`Library: playlists=2 liked=858 history=200 local_files=933 remote_local=933`, `applied_packets=1`,
`covers_written=653`, секретов в отчёте не найдено. Вывод: код Sync Protocol v1 и применение
пакета работают; LAN-подключение на этом ПК блокирует сетевой экран/профиль сети, а не протокол.

## Очистка

«Очистка своих данных» (Настройки → Конфиденциальность / wipe) удаляет `logs/` и `bug-reports/`
вместе с остальными app-owned файлами (`imports/`, `sync-backups/`, `export-tmp/`). Тест wipe
проверяет эти каталоги.

## Тесты и проверки

- `cargo test`: 302 passed (299 на момент beta.3 + 3 новых теста P2/P3-2/P3-8), включая тесты `logging` (JSONL-формат, ротация, debug-переключатель),
  `diagnostics` (сводки без токенов, сводка библиотеки), контракт Kotlin/init.gradle
  (`DiagLog.kt`, копирование всех `*.kt` кроме `MainActivity.kt`), wipe (`logs/`, `bug-reports/`).
- На Galaxy M22 (Android 13): установлен `0.2.8-beta.2` (20802), в **Настройки → Диагностика**
  проверены переключатель debug-лога, ввод жалобы и сохранение отчёта через SAF в
  `/sdcard/Music/OpenWave`; отчёт 4 706 байт (первый тест) и 21 009 байт (после sync) содержит
  системную/сетевую сводку, Rust-лог, `android.log` и жалобу; поиск секретов (`openwave-sync`,
  `"token"`, `"ct":`, `SECRET`) — 0 совпадений.
- Desktop: `target/debug/openwave.exe` (профиль тестовый профиль данных под `Downloads`) пишет
  `logs/openwave.log`; в логе зафиксированы `host_starting → host_ready (covers=653,
  package_bytes=31520268) → pair_request → pair_waiting_confirmation → pair_confirmed →
  package_delivered → ack_request` через loopback-туннель.

## Сборка 0.2.9-beta.4

- APK: `OpenWave-Android-0.2.9-beta.4-arm64-v8a-release.apk` (asset релиза; локально — `dist/`)
- Размер: 23 562 012 байт (22.47 МБ), только `arm64-v8a`
- SHA-256: `34b8531e65c0ad34a2802baf29e4f77cb97e44576f132d56701a87fe5de5c7df`
- Build reference: `af05fdb12d3a` (публичный коммит кода; docs/release-коммит может быть новее)
- Комплект рассылки: `OpenWave-Android-0.2.9-beta.4-first-beta.zip` (asset релиза; SHA-256 — в
  `SHA256SUMS` релиза)
- Подпись V2: `CN=OpenWave Beta`, SHA-256 `a151114523d94df992e798a972212b89e502aed08fd0a63bb231ae0649bd2b4f`
- Изменения: «Волна» — мгновенная смена волны при изменении настроения (`wave_retune` →
  `wave_play reason=retune`), подбор от поиска под настроение/энергию и radio от подходящих
  исполнителей, локальный fallback только при пустом каталоге и без PC-заглушек, блок «Как
  собирается волна» в шторке, диагностика `wave_start/fetch/play/retune/refill/error`;
  мобильные свайпы переписаны на touchmove/touchcancel с direction-lock и `touch-action`
  (вверх/вниз полноэкранного плеера и влево/вправо next/previous). `cargo test`: **326 passed,
  0 failed, 2 ignored**.

## Предыдущая сборка 0.2.9-beta.3

> **Примечание для публичного репозитория.** Хеши коммитов в разделах о сборках относятся к
> приватной истории разработки (`master`) и не входят в публичный `main`; сборки beta.1–beta.5
> не публиковались на GitHub. Первый публичный релиз — beta.6; актуальные артефакты — в GitHub
> Releases. Полная таблица сетевых обращений и приватность — в [PRIVACY.md](PRIVACY.md).

- APK: `OpenWave-Android-0.2.9-beta.3-arm64-v8a-release.apk` (asset релиза; локально — `dist/`)
- Размер: 23 362 068 байт (22.28 МБ), только `arm64-v8a`
- SHA-256: `a921a2498e325dbde491f1f7f0bb7726f012e5ddf43d9cd7f1b25899225133d3`
- Build reference: `be3371bfec01` (приватная история разработки; не коммит публичного `main`)
- Комплект рассылки: `OpenWave-Android-0.2.9-beta.3-first-beta.zip` (asset релиза)
  (22 143 770 байт, SHA-256 `4e33f94fb965360d4e20a9f5454475973e54597e3620f661a3946ab3be7c505f`)
- Подпись V2: `CN=OpenWave Beta`, SHA-256 `a151114523d94df992e798a972212b89e502aed08fd0a63bb231ae0649bd2b4f`
- Изменения: автопоиск ПК в Wi-Fi (UDP 41286) и подключение одним нажатием в синхронизации,
  карточка «Синхронизация с ПК» на главной и кнопка «С ПК» в Медиатеке, инструкция по обходу
  блокировки APK (Play Protect/Auto Blocker) и `scripts/install-android.*`; диагностика и
  логирование без изменений. `cargo test`: **306 passed, 0 failed, 2 ignored**.
- Живая приёмка §5 проводилась на beta.5; PC-audio/диагностика в beta.6 не менялись.

## Предыдущая сборка 0.2.8-beta.5

- APK: `dist/OpenWave-Android-0.2.8-beta.5-arm64-v8a-release.apk`
- Размер: 23 338 096 байт (22.26 МБ), только `arm64-v8a`
- SHA-256: `fa7d8a33fd6f53194d2be7d2190b7f8f18da388ceacd88718bfc7c7d347a9670`
- Build commit: `21c170da67be` (`chore(release): bump Beta to 0.2.8-beta.5 (versionCode 20805)`)
- Фикс `2010623`: `OpenWaveNetworkMonitor` переведён на `registerDefaultNetworkCallback` с
  callback-scoped `currentNetwork`/`NetworkCapabilities`; `onLost` сразу публикует
  `online=false`, не перечитывая устаревший `ConnectivityManager.activeNetwork`. Это закрыло
  найденный на живой приёмке beta.4 дефект: включение авиарежима во время активной загрузки не
  ставило очередь на паузу.
- versionName `0.2.8-beta.5`, versionCode `20805`, applicationId `app.openwave.player`
- Подпись V2: постоянный release-keystore `CN=OpenWave Beta`, SHA-256
  `a151114523d94df992e798a972212b89e502aed08fd0a63bb231ae0649bd2b4f`
- `cargo test`: **302 passed, 0 failed, 2 ignored**; контракт монитора сети проверяет
  `registerDefaultNetworkCallback(callback)`, `currentNetwork`, `onLost` → `emitOffline()` →
  `publishState(false, false, false)`.
- Живая приёмка §5: выполняется на этом артефакте; результаты фиксируются в
  [PC_AUDIO_DOWNLOAD.md](PC_AUDIO_DOWNLOAD.md).

## Предыдущая сборка 0.2.8-beta.4

- APK: `dist/OpenWave-Android-0.2.8-beta.4-arm64-v8a-release.apk`
- Размер: 23 337 220 байт (22.26 МБ), только `arm64-v8a`
- SHA-256: `6a84976933534919c5c2e09cf77b9584a6abc2039c3fda3d110c5160dbcb57f1`
- Build commit: `374a6a1fbcd7` (`chore(release): bump Beta to 0.2.8-beta.4 (versionCode 20804)`)
- Фикс P2/P3-2/P3-8: `db5055e`; см. [PC_AUDIO_DOWNLOAD.md](PC_AUDIO_DOWNLOAD.md)
- versionName `0.2.8-beta.4`, versionCode `20804`, applicationId `app.openwave.player`
- Подпись V2: постоянный release-keystore `CN=OpenWave Beta`, SHA-256
  `a151114523d94df992e798a972212b89e502aed08fd0a63bb231ae0649bd2b4f`
- `aapt2`: `OpenWaveDownloadService` `exported=false`, `foregroundServiceType=0x1`
  (`dataSync`); `FOREGROUND_SERVICE_DATA_SYNC` присутствует, `ACCESS_WIFI_STATE` отсутствует.
- `cargo test`: **302 passed, 0 failed, 2 ignored** (добавлены тесты `network_pause_marks_active_jobs_and_preserves_progress`,
  `wifi_only_toggle_contract_pauses_on_current_network`, `active_job_tap_shows_already_queued_toast`;
  контракт отклоняет `acquire(6L`).
- Живая приёмка §5 выявила дефект монитора сети в авиарежиме; исправлен в `0.2.8-beta.5` (`2010623`).

## Предыдущая сборка 0.2.8-beta.3

- APK: `dist/OpenWave-Android-0.2.8-beta.3-arm64-v8a-release.apk`
- Размер: 23 337 368 байт (22.26 МБ), только `arm64-v8a`
- SHA-256: `db7481fc267da7424ee3edab08e6c515946fc13693c4c8ec36005484f17ded19`
- Build commit: `aba90c6a2e00` (`chore(release): bump Beta to 0.2.8-beta.3 (versionCode 20803)`)
- versionName `0.2.8-beta.3`, versionCode `20803`, applicationId `app.openwave.player`
- Подпись V2: постоянный release-keystore `CN=OpenWave Beta`, SHA-256
  `a151114523d94df992e798a972212b89e502aed08fd0a63bb231ae0649bd2b4f`
- Финальная проверка на Galaxy M22: установлен `20803`/`0.2.8-beta.3`; баг-репорт из
  Settings → Diagnostics сохранён через SAF (`/sdcard/Music/OpenWave/openwave-bug-20261230-212921885.txt`,
  23 460 байт) поверх уже синхронизированной библиотеки (`playlists=2 liked=858 history=200
  local_files=933 remote_local=933 applied_packets=1`), в logcat зафиксирован `save_file_ok`,
  секретов в отчёте — 0. Desktop `target/debug/openwave.exe` после пересборки запущен с
  тестовым профилем, медиа-сервер слушает `41239`, `logs/openwave.log` пишется.
