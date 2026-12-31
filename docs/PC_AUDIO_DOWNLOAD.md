# OpenWave Android 0.2.9-beta.4 — «Аудио с ПК»

> **Примечание для публичного репозитория.** Это отчёт о внутренней приёмке и техническая
> спецификация подсистемы PC-аудио. Хеши коммитов ниже относятся к приватной истории разработки
> (`master`) и не входят в публичный `main`; сборки beta.1–beta.5 не публиковались на GitHub
> (первый публичный релиз — beta.6). Актуальные артефакты — в GitHub Releases.

Feature-релиз подсистемы сохранения PC-локального аудио на телефоне после Sync Protocol v1.
Стабилизационные исправления Beta.2 остаются в основе; протокол синхронизации не менялся
(массовой загрузке новый QR не нужен — используется сохранённый `media_server` из
`sync-state.json`). В `0.2.8-beta.4` закрыты P2 и P3-2/P3-8; в `0.2.8-beta.5` — найденный на
живой приёмке дефект монитора сети (авиарежим не ставил активную загрузку на паузу).
`0.2.9-beta.1` (beta.7) меняет фоновую работу закачки ради батареи: `WakeLock`/`WifiLock`
удерживаются только во время активной передачи (`running`), без low-latency Wi-Fi; очередь
`waiting/paused/stop` не держит foreground-сервис и локи, а проверка ПК идёт только при
открытом приложении с экспоненциальным backoff. В уведомлении закачки добавлены Pause/Cancel
(JNI-действия в Rust), опрос сети/Back/клавиатуры переведён на событийные каналы, а для
больших очередей показывается оценка объёма/времени и совет скачивать на зарядке.
`0.2.9-beta.2` фиксит фоновое переключение треков/media-keys на заблокированном экране
(сырые tokio-consumer'ы), `0.2.9-beta.3` сериализует операции контроллера (ops-lock),
добавляет fallback мёртвого UI-потребителя и точечные shared-геттеры/dirty-биты; `0.2.9-beta.4`
переводит смену настроения «Волны» на мгновенную пересборку и чинит мобильные свайпы
(touchmove/touchcancel, свайпы влево/вправо для next/previous); PC-аудио код не менялся.
Синхронизация и PC-аудио требуют
**OpenWave Windows Desktop Companion — Experimental Beta 0.2.9-beta.4** из этого же релиза
(upstream OpenWave 0.2.7 не содержит sync/media-сервер).

## Актуальная сборка (0.2.9-beta.4)

- APK: `OpenWave-Android-0.2.9-beta.4-arm64-v8a-release.apk` (asset релиза; локально — `dist/`)
- Размер: 23 562 012 байт (22.47 МБ), только `arm64-v8a`
- SHA-256: `34b8531e65c0ad34a2802baf29e4f77cb97e44576f132d56701a87fe5de5c7df`
- Build reference: `af05fdb12d3a` (публичный коммит кода; docs/release-коммит может быть новее)
- Комплект рассылки: `OpenWave-Android-0.2.9-beta.4-first-beta.zip` (asset релиза; SHA-256 — в
  `SHA256SUMS` релиза)
- versionName `0.2.9-beta.4`, versionCode `20904`, applicationId `app.openwave.player`
- Подпись V2: постоянный release-keystore `CN=OpenWave Beta`, SHA-256
  `a151114523d94df992e798a972212b89e502aed08fd0a63bb231ae0649bd2b4f`
- `cargo test`: **326 passed, 0 failed, 2 ignored** (Desktop baseline)
- Живая приёмка §5 выполнена на `0.2.8-beta.5` (см. ниже); PC-audio код с тех пор менялся
  только в части батареи/уведомлений beta.7 и требует приёмочного прогона beta.7/0.2.9-beta.4.

## Предыдущая сборка (0.2.8-beta.5)

- APK: `dist/OpenWave-Android-0.2.8-beta.5-arm64-v8a-release.apk`
- Размер: 23 338 096 байт (22.26 МБ), только `arm64-v8a`
- SHA-256: `fa7d8a33fd6f53194d2be7d2190b7f8f18da388ceacd88718bfc7c7d347a9670`
- Build commit: `21c170da67be`
- Фиксы: P2/P3-2/P3-8 — `db5055e`; сеть/авиарежим — `2010623`

## Историческая сборка (0.2.8-beta.1)

- APK: `dist/OpenWave-Android-0.2.8-beta.1-arm64-v8a-release.apk`
- Размер: 23 296 288 байт (22.22 МБ), только `arm64-v8a`
- SHA-256: `c751318282e7052708ad7af13b7501c5e94adaa2bae929d305bb509994d7c44c`
- Build commit: `7912d850c180` (`chore(release): bump Beta to 0.2.8-beta.1 (versionCode 20801)`)
- versionName `0.2.8-beta.1`, versionCode `20801`, applicationId `app.openwave.player`
- Предыдущий стабилизационный релиз Beta.2 (`0.2.7-beta.2`, `233f89a5…`) остаётся отдельным
  артефактом.

## Коммиты итерации

| Этап | Коммит | Содержание |
|---|---|---|
| 1 | `a9664b3` | `POST /media/v1/manifest` (`purpose=media-manifest`) под AES-GCM + private/loopback peer-check; полный реестр без списка id; `available=false` для отсутствующих/неподдерживаемых; `size/ext/mtime_ms` без обязательного sha256; `MediaClient::manifest()`; тест на 1203 записи |
| 2 | `1226217` | `features::pc_downloads`: персистентная последовательная очередь `pc-downloads.json` (`schema_version: 1`, атомарная запись), восстановление после перезапуска, C2 `sync.download.source_gone`; `sync_download.rs` удалён; `Library::relink_downloaded_batch` + батчи до 32 с одним flush `library.json`; `pc-downloads.json` в `OWN_FILES`/wipe-тестах; `quiesce` → `halt()` |
| 3 | `7d22b7a` | Докачка из фактического `.part`: сверка `size`/`ext`, рестарт при изменении файла (не более 1), клиентский гарант против `offset >= size → eof=true`, persist каждые 8 МиБ + на смену состояния, очистка `.part` на терминальных ошибках; preflight свободного места перед каждой задачей через `freeSpace` (C5); logcat-лог `pc_download start/meta/checkpoint/restart` |
| 4 | `b581624` | `pc_downloads_ui`: оффер после sync, повторно из «Настройки → Хранилище → Аудио с ПК» и «Библиотека → Загрузки → С ПК»; выбор все/избранное/плейлист, Wi-Fi-only, блокировка при нехватке места; `enqueue_plan` с размерами из манифеста; для одиночного тапа размер берётся из манифеста до preflight |
| 5 | `d04435d` | `OpenWaveDownloadService.kt` (`dataSync` FGS, `exported=false`, уведомление с прогрессом, WifiLock + PARTIAL_WAKE_LOCK на передаче); `ConnectivityManager → nativeOnNetworkState → Rust-watcher`; авиарежим/Wi-Fi-only — пауза + тост + авто-возобновление; `WaitingForPc` ping каждые ~5 с; C7 отказ фонового старта → очередь `Queued` + повтор на foreground; контракт-тест расширен |
| Release beta.1 | `7912d85` | Версия `0.2.8-beta.1` / `20801` (не утверждена к рассылке) |
| Fix P2/P3 | `db5055e` | **P2:** `set_wifi_only(true)` снимает `current_net()`; при `!wifi_ok` (мобильная сеть/офлайн) тем же путём, что `handle_network_change`, переводит `Queued`/`Downloading`/`WaitingForPc` в `Paused` с `sync.download.wifi_wait` (или `no_network`), забирает и отменяет `CancellationToken` активной загрузки, сохраняет `wifi_only` и причины паузы одним `save_engine`, публикует очередь и показывает тост; `.part`/байты сохраняются для докачки. **P3-2:** `PARTIAL_WAKE_LOCK.acquire()` без 6-часового таймаута (`releaseLocks` симметричен на pause/wait/stop/destroy). **P3-8:** повторный тап «скачать» по `Queued`/`Downloading` показывает тост `sync.download.already_queued` (ключ во всех 15 локалях). Тесты: 302 passed |
| Release beta.4 | `374a6a1` | Версия `0.2.8-beta.4` / `20804` (промежуточная, не утверждена) |
| Fix network | `2010623` | Живая приёмка beta.4 выявила: при включении авиарежима `onLost` перечитывал `activeNetwork`, который ещё указывал на Wi-Fi, поэтому Rust не получал `online=false` и загрузка продолжалась. `OpenWaveNetworkMonitor` переведён на `registerDefaultNetworkCallback` с callback-scoped `currentNetwork`/`NetworkCapabilities`: `onAvailable`/`onCapabilitiesChanged` публикуют caps, `onLost` сразу публикует `offline`; контракт-тест закрепляет это. `cargo test`: 302 passed |
| Release beta.5 | `21c170d` | Версия `0.2.8-beta.5` / `20805`; кандидат на приёмку §5 |

## Обязательные условия ТЗ

- **C1** — запрос `/media/v1/manifest` пустой (`{}`), полный манифест фильтруется на клиенте;
  лимит тела media-роутов 64 КиБ не зависит от размера библиотеки (тест 1203 записи).
- **C2** — при старте задачи проверяется `is_remote_local(old_id)`; исчезнувший placeholder
  даёт `Error("sync.download.source_gone")`, в job хранится снапшот `title`; восстановление
  `Downloading`/`WaitingForPc` → `Queued`, готовый файл после crash до relink подхватывается.
- **C3** — очередь последовательная (`QueueDoc::scan` + один worker), одна активная загрузка.
- **C4** — `src/features/sync_download.rs` удалён; вызовы из `tracks/list.rs`, `tracks/menu.rs`
  идут в `pc_downloads`; контракт-тест проверяет отсутствие файла.
- **C5** — `free_space_bytes()` вызывается перед каждой задачей (Android `StatFs` через
  `platformCall("freeSpace")`), сравнение `total_size + 8 МиБ` резерва; при нехватке —
  `sync.download.no_space` до записи чанков.
- **C6** — в манифест добавлено только `FOREGROUND_SERVICE_DATA_SYNC`;
  `ACCESS_NETWORK_STATE` и `WAKE_LOCK` уже присутствовали; `ACCESS_WIFI_STATE` не добавлен;
  WifiLock берётся с обработкой `Throwable`.
- **C7** — отказ `startForegroundService` из фона ловится в Kotlin, вызывается
  `nativeOnDownloadServiceBlocked()`; Rust переводит активную задачу в `Queued` (сохраняя
  `.part`) и останавливает worker; `MainActivity.onResume` → `nativeOnAppForeground()`,
  watcher снимает блокировку, повторяет запуск сервиса и очередь.

## Автотесты и сборка

- `cargo test`: **294 passed, 0 failed, 2 ignored**.
- Контракт-тест (`features::pc_downloads::tests::android_contract_covers_download_service_and_network_bridge`)
  проверяет: ветки `freeSpace`/`logPcDownload`/`downloadService` в `MainActivity.platformCall`,
  JNI-экспорты `nativeOnNetworkState`/`nativeOnDownloadServiceBlocked`/`nativeOnAppForeground`,
  `OpenWaveDownloadService` (`dataSync`, WifiLock, PARTIAL_WAKE_LOCK, отсутствие
  `getStringExtra`), манифест-инъекции init-скрипта, `FOREGROUND_SERVICE_DATA_SYNC` и
  отсутствие `ACCESS_WIFI_STATE`, связки этапов 1 и 3 (`/media/v1/manifest`,
  `media-manifest`, `download_resumable`, `offset == size`).
- Android debug-сборка: успешно (`OpenWave-Android-0.2.7-beta.2-arm64-v8a-debug.apk`,
  SHA-256 `9d69d01235e7c07ce8375d723d51ca4dd4ff4f411bcfd96a26e1313ad8091ef0`).
- Signed release-сборка `0.2.8-beta.1`: успешно, V2-подпись проверена, `aapt2`:
  - `OpenWaveDownloadService`: `exported=false`, `foregroundServiceType=0x1` (`dataSync`);
  - `OpenWavePlaybackService`: `exported=true`, `foregroundServiceType=0x2` (`mediaPlayback`);
  - права: `INTERNET`, `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_MEDIA_PLAYBACK`,
    `FOREGROUND_SERVICE_DATA_SYNC`, `POST_NOTIFICATIONS`, `WAKE_LOCK`, `CAMERA`,
    `RECORD_AUDIO`, `ACCESS_NETWORK_STATE` — новых прав кроме `FOREGROUND_SERVICE_DATA_SYNC` нет.

## Живая приёмка на Galaxy M22 (§5 ТЗ)

Выполнена на подписанном релизе **`0.2.8-beta.5`** (20805, build commit `21c170da67be`) на
Galaxy M22 (Android 13, Samsung Galaxy M22) с Desktop OpenWave и тестовой копией коллекции
(отдельный тестовый профиль данных). Медиа-сервер на тестовом ПК доступен телефону через loopback-туннель
`adb reverse` (LAN-порт на этом ПК блокирует брандмауэр Windows); для проверки resume/обрывов
использовался также throttled TCP-proxy 80 КБ/с. Время в логах Android — локальное UTC+3;
в баг-репортах — UTC. Отчёты: `/sdcard/Music/OpenWave/openwave-bug-20261230-224545444.txt`
(168 558 байт) и `openwave-bug-20261230-230315989.txt` (168 633 байта), секретов — 0.

| № | Критерий §5 | Результат на beta.5 |
|---|---|---|
| 1 | Оффер после sync, «Избранное» → «Скачать выбранное», очередь переживает перезапуск | ✅ **PASS (живой)**. После sync (пакет `4c97ac75…`, preview: 2 плейлиста, 933 локальных только на ПК, 856 лайков, 200 истории, 653 обложки) открылся оффер: «На ПК: 930 локальных треков · 2.5 GB», «Свободно на устройстве: 36.5 GB», «Не найдено на ПК: 3». Выбрано «Избранное (828)» → «Выбрано: 828 треков · 2.0 GB» → «Скачать выбранное»: `state=running count=828`. После `force-stop` и relaunch: `state=queued count=828` и `pc_download event=start offset=0 total=5416445 id=local-cd2ee676…` — та же задача продолжилась. Очередь также пережила серию перезапусков на 891 задаче. После теста очередь отменена, `state=stop count=0`, сервис `onDestroy`. |
| 2 | Kill-тест посреди загрузки | ✅ **PASS (живой)**. Задача `local-2559bd6c…` (`total=3513677`) стартовала с `offset=0`; после `meta` (первый чанк 1 048 576 байт) процесс остановлен в 01:47:53, после relaunch в 01:47:59: `event=start offset=1048576 total=3513677` для того же id. Аналогично ранее: `local-65aaa777…` `0 → 1048576`, `local-268ae3c5…` `0 → 1048576`. `.part` не сбрасывается. |
| 3 | Экран выключен 10 минут: прогресс, уведомление, FGS+WifiLock+WakeLock | ✅ **PASS (живой, с оговоркой)**. На beta.5 экран выключен в 01:48:27; окно наблюдения 10 мин 45 с (до 01:59:12): `mWakefulness=Dozing`, один кратковременный подъём экрана ОС в t=189 с (01:51:37) сразу погашен watchdog’ом (`reoffs=1`), далее снова Dozing. За это время `starts=14`, `metas=13` (загрузки шли: `sv moscow`, `мир приколов`, `уходит транспорт` и др.). `PARTIAL_WAKE_LOCK 'openwave:download'` удерживался (ACQ 01:47:59), `WifiLock{openwave:download}` удерживался, уведомление `pkg=app.openwave.player id=4101 channel=openwave_downloads` присутствовало. |
| 4 | Авиарежим → Paused(no_network)+тост → автопродолжение; ПК закрыт → WaitingForPc; ПК открыт → ping ~5 с и автопродолжение | ✅ **PASS (живой)**. На beta.5: `cmd connectivity airplane-mode enable` → `network: state {"online":false,"wifi":false,"metered":false}` (01:32:41), `state=paused … text=Нет подключения к сети. Загрузка продолжится автоматически…`, тост на экране; после возврата сети (01:33:08) — `state=queued/running`, `event=start offset=1048576 total=2729821` для `local-268ae3c5…`. Desktop остановлен в 01:33:20 → `state=waiting` («ПК недоступен…») в 01:33:24; Desktop запущен в 01:34:09 (порт 41239 поднят в 01:34:13) → телефон автоматически возобновил ту же задачу в 01:34:13.244 с `offset=1048576`. **P2** (переключение «только Wi-Fi» на мобильной сети) подтверждён автотестами/контрактом (`network_pause_marks_active_jobs_and_preserves_progress`, `wifi_only_toggle_contract_pauses_on_current_network`); живой сценарий с mobile data не воспроизводился (на устройстве использовался Wi-Fi). |
| 5 | Файл удалён/изменён на ПК | ✅ **PASS (живой)**. Тестовый профиль подменял путь конкретного id на копию в `Downloads` (оригиналы не трогались). Удаление копии во время загрузки `local-7846f3eb…` → `download_error HTTP 404`, задача `Error`, `error=sync.download.missing_on_pc`, `bytes=0` (`.part` удалён). Изменение копии `1115371 → 557685` байт → `media_client download_file_changed_restart` (`offset=1048576`, `reported_size=557685`, `expected_size=1115371`, `restarts=1`), `pc_download event=restart offset=0 total=557685`, `meta total=557685`; задача завершилась файлом 557 685 байт. Тост `sync.download.changed_restart` вызывается в `on_restart` (код + событие `restart`). |
| 6 | Мало места: `pc.offer.no_space` и per-job `sync.download.no_space` до записи байтов | ⚠️ **НЕ ПРОВЕРЕНО В ЖИВУЮ**. На M22 свободно 36.5 ГБ; безопасно занять ~37 ГБ для живого теста нельзя (заполнение `/data`). Логика покрыта тестами `space_ok` (резерв 8 МиБ, отказ до старта) и кодом preflight перед каждой задачей (`free_space_bytes` → `space_ok` → `sync.download.no_space` до чанков); в логах живых загрузок `host: freeSpace` вызывался на каждой задаче. |
| 7 | После завершения: нет «Только на ПК»; один flush library.json на батч; wipe чистит очередь/файлы и останавливает сервис | ✅ **PASS (живой + баг-репорт)**. После скачивания 39 треков: `Library: playlists=2 liked=858 history=200 local_files=933 remote_local=894 relinked=39`; `batch_relink_start/done count=1`, затем `count=10`, `count=4`, при отмене — `count=19`, при простое — `count=32` (очередь 891→859), по одному flush на батч. Скачанный локальный «misery.» ищется без бейджа «Только на ПК» и играет. Wipe: `state=stop count=0`, `host: wipePlayback`, `download: service_onDestroy`, `playback: service_onDestroy`; после закрытия и повторного запуска — онбординг с нуля, `OpenWaveDownloadService` не запущен, уведомлений 0; wipe-тест удаляет `logs/`, `bug-reports/`, `pc-downloads.json`, `imports/` и `.part`. |
| 8 | Регрессия: воспроизведение, очередь плеера, онлайн-загрузки | ✅ **PASS (частично живой)**. После скачивания «misery.» (pupsies) открывается и играет: `PlaybackState PLAYING`, позиция 0:00→0:08.8, пауза работает; полноэкранный плеер и очередь плеера открываются, следующий трек `HEAVENLY JUMPSTYLE` играет. Онлайн-загрузки не запускались живьём (код не менялся); `cargo test` и bridge-контракт — 302 passed. |
| 9 | `cargo test` + bridge-контракт | ✅ **PASS**: 302 passed, 0 failed, 2 ignored; контракт включает ветки Kotlin↔Rust, `registerDefaultNetworkCallback`/`onLost`, P2/P3-8 и отсутствие `acquire(6L`. |

Найденные на живой приёмке дефекты и исправления:

- **beta.4 → beta.5 (`2010623`)**: включение авиарежима во время активной загрузки не ставило
  очередь на паузу — `OpenWaveNetworkMonitor.onLost` перечитывал `ConnectivityManager.activeNetwork`,
  который ещё мог возвращать исчезающую Wi-Fi сеть, JSON не менялся и Rust не получал
  `online=false`. Исправлено переходом на `registerDefaultNetworkCallback` с callback-scoped
  `currentNetwork`/`NetworkCapabilities`; на beta.5 живой авиарежим сразу даёт
  `online=false` и `Paused("sync.download.no_network")` с тостом и автопродолжением.
- **beta.3 → beta.4 (`db5055e`)**: P2 (`set_wifi_only(true)` при `!wifi_ok` немедленно отменяет
  токен и переводит активные/ожидающие задачи в `Paused("sync.download.wifi_wait")` с
  сохранением `.part`), P3-2 (`WakeLock.acquire()` без 6-часового таймаута), P3-8 (тост
  `sync.download.already_queued` при повторном тапе по активной задаче).

Примечание к состоянию телефона после приёмки: очередь PC-загрузок и
`OpenWaveDownloadService` остановлены (`state=stop count=0`, `service_onDestroy`), но
`OpenWavePlaybackService` (playback-FGS Media3) может оставаться в памяти с поставленной на
паузу дорожкой (0:14, «misery.» из теста №8) — для музыкального плеера это штатное состояние,
а не зависшая загрузка. Wipe-тест и последующий чистый запуск при этом подтверждены
(`service_onDestroy` у обоих сервисов, онбординг с нуля); после приёмки на beta.5 заново
выполнена синхронизация библиотеки без запуска очереди PC-загрузок.

## Вне этой итерации

Перенос онлайн-загрузок (`downloads/`) на общий движок, единый экран «Офлайн-аудио»,
авто-экспорт в публичную `Music/OpenWave` (sink-абстракция заложена), Sync Protocol v2
(повторная/двусторонняя синхронизация). Ограничения: Android 15+ `dataSync` FGS имеет
6-часовой лимит (для LAN обычно минуты); на Samsung при агрессивной оптимизации батареи
может понадобиться разрешить фоновую работу — в панели «С ПК» есть заметка.
