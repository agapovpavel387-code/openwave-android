# OpenWave Sync Protocol v1

Спецификация защищённой локальной синхронизации коллекции **Desktop → Android**.
Протокол полностью отделён от Phone Remote (управление воспроизведением по локальному HTTP)
и Listen Together / Share (Nostr): у них свои порты, ключи, форматы и время жизни.

Реализация: `src/sync/` (`crypto.rs`, `protocol.rs`, `merge.rs`, `state.rs`, `host.rs`,
`client.rs`), UI — `src/features/sync.rs`, Kotlin-мост — `mobile/android/MainActivity.kt`
(`scanQr`, `deviceInfo`), сборка — `scripts/build-android-release.ps1`.

## 1. Модель угроз и границы

- Оба устройства находятся в одной частной сети (RFC1918) либо на loopback (тесты).
  Сервер принимает только loopback и адреса из сетей, перечисленных `backend::remote::networks()`;
  остальные соединения получают `403 forbidden`.
- Синхронизация одноразовая: одна сессия обслуживает один снимок библиотеки и завершается
  после ACK, отмены или истечения срока.
- Никакие токены, пароли, OAuth-секреты, `spotify-auth.json`, `settings.toml`-поля с
  учётными данными и абсолютные пути Windows/Android не передаются.
- Пакет содержит только метаданные и обложки; физические аудиофайлы не передаются.
- Desktop — источник истины при первом переносе; данные, существующие только на Android,
  не удаляются.

## 2. Сопряжение, QR и автопоиск

Desktop создаёт сессию (`host::start_host`) и показывает QR с URI:

```
openwave-sync://v1/<sid>?h=<ipv4>&p=<port>&t=<token_b64url>
```

- `sid` — 16 случайных байт (32 hex-символа), идентификатор сессии.
- `token` — 32 случайных байта (256 бит). Он не отправляется в HTTP-телах запросов/ответов,
  но входит в QR/ссылку и в **UDP-beacon автопоиска** (см. «Автопоиск по локальной сети»):
  beacon рассылается открытым текстом по локальной подсети каждый секунду, пока на ПК открыто
  окно синхронизации. То есть `token` доступен любому устройству в той же локальной сети;
  подключение всё равно требует подтверждения на ПК и сверки 6-значного SAS-кода.
- `h` — IPv4-адрес Desktop в локальной сети, `p` — случайный эфемерный TCP-порт.
- Android сканирует QR камерой (`scanQr` → `zxing-android-embedded` + runtime-разрешение
  `CAMERA`), вставляет строку из буфера («Вставить ссылку») или подключается по найденному
  beacon одним нажатием.

Сервер поднимается на `0.0.0.0:<random port>` (axum) и сам по себе не отдаёт данных:
до подтверждения пользователем на ПК любой запрос к `/sync/v1/package` отклоняется.

### Автопоиск по локальной сети (UDP beacon)

- Desktop (`sync::discovery::announce`) рассылает JSON-beacon на `UDP 41286` по
  subnet-directed broadcast адресам всех локальных сетей (`ip | ~mask`, например
  `192.168.0.255:41286`) раз в секунду, пока сессия ждёт сопряжения; при отмене/истечении
  сессии (`CancellationToken`) рассылка прекращается. Формат:
  `{"kind":"openwave-sync","v":1,"name":"<имя ПК>","link":"openwave-sync://v1/..."}`.
- Android (`sync::discovery::ensure_listener`) слушает `0.0.0.0:41286`, проверяет пакет
  (`kind`, `v`, размер ≤ 2 КиБ, `SyncLink::from_uri`), хранит найденные ПК 6 секунд и
  показывает кнопку «Подключиться к <имя ПК>», которая передаёт ссылку в тот же `begin`, что
  QR/вставка ссылки. SAS-код и подтверждение на ПК сохраняются без изменений.
- **Приватность:** beacon видит любое устройство в той же локальной сети (L2-сегменте), включая
  гостевые устройства. В общих/гостевых сетях не открывайте окно синхронизации без
  необходимости (или используйте доверенную сеть / USB-туннель); QR/ссылка — запасной способ
  подключения, но само окно синхронизации всё равно рассылает beacon, пока открыто.
- **P2 (спуфинг):** устройство из той же подсети может подделать beacon (имя «Мой ПК», ссылка
  на поддельный хост). Криптография защищает содержимое сессии, но не выбор хоста: защита —
  только сверка 6-значного SAS-кода с реальным экраном ПК и ожидаемого имени/момента
  подключения. Показывать IP хоста в окне подтверждения на ПК — желаемое улучшение следующей
  версии; в текущем UI подтверждения показываются имя устройства, платформа, версия и код.
- **P3 (известные ограничения):** UDP-listener на Android живёт всё время работы приложения
  (не только при открытом диалоге); если порт `41286` уже занят другим приложением/сокетом на
  телефоне, `discovery_listen_failed` пишется в лог, автопоиск тихо недоступен, а QR/ссылка
  продолжают работать. При нескольких ПК в сети показывается список найденных.

### Переопределение портов и LAN-мост

По умолчанию sync-сервер берёт эфемерный порт, а медиа-сервер — `41239`. Для LAN-моста
(например, когда входящие соединения к `openwave.exe` блокирует брандмауэр Windows, но
разрешён `node.exe`) порты можно зафиксировать переменными окружения:

| Переменная | Назначение | По умолчанию |
|---|---|---|
| `OPENWAVE_SYNC_BIND_PORT` | локальный порт, на котором слушает sync-host | `0` (эфемерный) |
| `OPENWAVE_SYNC_PUBLIC_PORT` | порт, который попадает в QR/ссылку | фактический порт bind |
| `OPENWAVE_MEDIA_BIND_PORT` | локальный порт media-сервера | `41239` |
| `OPENWAVE_MEDIA_PUBLIC_PORT` | порт media-сервера в `package.media_server` | `41239` |

`scripts/sync-lan-bridge.mjs` слушает `0.0.0.0:41238` (sync) и `0.0.0.0:41239` (медиа) и
пересылает их на `127.0.0.1:41237` и `127.0.0.1:41241`; Desktop при этом запускается с
`OPENWAVE_SYNC_BIND_PORT=41237`, `OPENWAVE_SYNC_PUBLIC_PORT=41238`,
`OPENWAVE_MEDIA_BIND_PORT=41241`, `OPENWAVE_MEDIA_PUBLIC_PORT=41239`.
`scripts/allow-firewall.ps1` (PowerShell, UAC) добавляет/проверяет/удаляет входящее правило
брандмауэра Windows для `openwave.exe` (`-Action allow|status|remove`). Оба инструмента не
меняют протокол и шифрование: мост пересылает уже зашифрованные тела envelope.

### Окна времени

- Ожидание сканирования/подтверждения: 120 с на попытку сопряжения (`PAIR_WINDOW`).
- Вся сессия: 15 минут (`SESSION_WINDOW`), затем `410 expired` и остановка сервера.
- Ожидание подтверждения на ПК: 90 с (`CONFIRM_TIMEOUT`).

## 3. Криптография (`src/sync/crypto.rs`)

- `HKDF-SHA256` (через `ring::hkdf`) от `token` с `salt = sid` и `info = purpose`:
  - `pair`, `package-request`, `package-response`, `ack` — ключи AES-256-GCM;
  - `sas` — ключ HMAC-SHA256 для кода подтверждения.
- Каждое тело запроса/ответа — AES-256-GCM (`ring::aead`) с 96-битным случайным nonce
  (`SystemRandom`), AAD = `v || sid || purpose`. Шифруется JSON целиком.
- Конверт: `Envelope { v, sid, n, ct }` (base64 standard для `n`/`ct`).
- SAS-код: 6 цифр из HMAC-SHA256(`token`, `sid`, `device_id`), показывается на обоих
  устройствах одновременно. Пользователь на ПК сверяет код с телефоном и нажимает
  «Подтвердить» или «Отклонить». Телефон проверяет код в зашифрованном ответе `pair`.
- Несовпадение `sid`, неверный ключ, повреждённый шифротекст, чужой `device_id` или
  неверный SAS → отказ без раскрытия данных.

## 4. HTTP API

Все тела — `Envelope`, `Content-Type: application/json`. Лимит тела 256 КБ на запрос
(пакет приходит в ответе; `payload_b64` до 96 МБ проверяется на клиенте).

### `POST /sync/v1/pair`

Запрос (`purpose=pair`): `PairHello { protocol, schema, device_id, device_name, platform, app_version }`.

Сервер проверяет `protocol == 1`, `schema == 1`, длину `device_id`. При первом запросе
создаёт SAS-код, переводит сессию в `Pending` и шлёт UI Desktop событие `HostEvent::Pending`
(имя устройства, платформа, версия, код). Ответ откладывается до нажатия кнопки:

- подтверждение → `PairOk { ok: true, protocol, schema, code, library_revision }`,
  статус `Paired`, событие `Paired`;
- отказ/таймаут → `408 rejected`, статус возвращается в `Waiting`, событие `PairExpired`.

Повторный `pair` того же `device_id` после подтверждения (например, после обрыва)
возвращает `PairOk` без повторного запроса подтверждения. Другой `device_id` в той же
сессии получает `403 forbidden`.

### `POST /sync/v1/package`

Запрос (`purpose=package-request`): `PackageRequest { device_id, protocol, schema }`.

Допускается только для `Paired`/`Delivered` и подтверждённого `device_id`.
Ответ (`purpose=package-response`):

```
PackageResponse {
  packet_id, schema_version, protocol_version, library_revision,
  sha256,        // SHA-256 точных байтов JSON-пакета (hex)
  payload_b64    // base64 этих байтов
}
```

Повторный GET разрешён до ACK (клиент ретраит при обрыве); каждый повтор получает тот же
неизменный пакет. После ACK сервер живёт ещё 500 мс и завершает работу.

### `POST /sync/v1/ack`

Запрос (`purpose=ack`): `AckRequest { device_id, packet_id, applied }`.
При `applied=true` сервер шлёт UI `HostEvent::Acked`, отвечает `{ok:true}` и закрывает сессию.
Неверный `packet_id`/`device_id` → `403 not_paired`.

Коды ошибок: `400 bad_request`, `403 forbidden|crypto|not_paired`, `405/409 unsupported_schema`,
`410 expired`, `408 rejected`, `426 unsupported_protocol`.

## 5. Пакет синхронизации (`protocol.rs`)

```jsonc
{
  "format": "openwave-sync-package",
  "schema_version": 1,
  "protocol_version": 1,
  "packet_id": "<uuid v4>",
  "library_revision": "<sha256 канонического JSON data>",
  "generated_ms": 0,
  "source": { "device_id", "name", "platform", "app_version", "git_commit" },
  "media_server": { "host": "192.168.0.10", "port": 41239, "token": "<base64url 32 bytes>" },
  "data": {
    "playlists": [{
      "id", "name", "created_ms", "updated_ms", "cover",
      "source": { "service", "link", "external_id", "imported_ms", "complete" },
      "tracks": [{ "track": Track, "origin": TrackOrigin }]
    }],
    "liked": [{ "track": Track, "origin": TrackOrigin }],
    "history": [{ "entry": HistoryEntry, "origin": TrackOrigin }],
    "local_files": [{ "track": Track, "origin": TrackOrigin }],
    "settings": SyncSettings,
    "covers": [{ "hash": "<16hex>", "data": "<base64 JPEG>" }],
    "lyric_offsets": [[track_id, ms]]
  }
}
```

- `TrackOrigin`: `{ service, external_id, url, matched, title, artists, album, duration_ms }` —
  провенанс импорта. Несопоставленные треки имеют id `pending:<service>:<hash>` и
  `origin.matched = false`; они видны в плейлистах как «Не найден».
- `PlaylistSource`: сервис/ссылка/внешний id/время импорта/полнота списка.
- `SyncSettings` — белый список платформенно-нейтральных настроек (язык, тема, акцент,
  low power, autoplay, double click, resume queue, pause on device change, качество,
  лирика, FX: reverb/bass/EQ/presets/drive/level/fade). Desktop-only поля, токены и
  `spotify_client_id` не входят.
- `media_server` (`#[serde(default)]`, необязательное аддитивное поле) — адрес и секрет
  постоянного медиа-сервера Desktop (см. раздел 11). Токен передаётся только внутри
  зашифрованного пакета и никогда не отправляется в открытом виде.
- `covers` — только обложки `owcover:<hash>`, на которые ссылаются передаваемые треки/плейлисты;
  лимит 1 МБ на обложку и 40 МБ суммарно.
- `local_files` — метаданные локальных треков Desktop (`local-<uuid>`) без путей.
- `library_revision` = SHA-256 от `serde_json::to_vec(&data)`; клиент пересчитывает её после
  расшифровки и сверяет с полем пакета.
- Ограничения: `MAX_PACKAGE_BYTES = 96 МиБ`; при превышении — `DamagedPackage`.

### Проверки на приёмнике

1. Расшифровка конверта (AEAD) и сверка `v`/`sid`.
2. `decode_payload`: base64 → лимит размера → SHA-256 == `sha256` из ответа → JSON.
3. `validate_package`: `format`, `protocol_version == 1`, `schema_version == 1`, уникальные
   непустые id плейлистов, корректные hash/base64/размер обложек.
4. Сверка `packet_id`, `library_revision`, версий с полями `PackageResponse` и пересчёт
   `library_revision` по `data`.
5. Проверка журнала применённых пакетов (`sync-state.json`): повторный `packet_id` →
   `already_applied` (пакет не применяется повторно).

Любое нарушение → ошибка до изменения библиотеки; пользователь видит ключ `sync.error.*`.

## 6. Слияние (`merge.rs`)

`merge(local_lib, local_settings, package, existing_covers) -> MergeOutput` — чистая функция,
не пишущая на диск; используется и для preview, и для apply (одинаковые правила).

- **Плейлисты**: по стабильному `id`. Новый — добавляется; совпадающий с отличающимся
  содержимым — обновляется, имя попадает в `playlist_conflicts` (конфликт показывается в
  preview и применяется по подтверждению); идентичный — без изменений. Android-only
  плейлисты сохраняются. Порядок треков и провенанс (`source`, `origin`) переносятся.
- **Лайки**: объединение без дубликатов по `track.id`; порядок Desktop первым, затем
  Android-only.
- **История**: по одному входу на `track.id`, побеждает более свежий `played_at_ms`;
  Android-only записи сохраняются; итог обрезается до `HISTORY_CAP`.
- **Локальные файлы**: реальные локальные файлы Android остаются; метаданные с ПК
  добавляются в `local_files`. Треки с ПК, которых нет на устройстве, получают
  `library.remote_local` (бейдж «Только на ПК» / «On PC only»); при импорте файла на
  Android `add_local_files` вызывает `relink_remote_local` (нормализованные title/artist,
  длительность ±2 с) и заменяет placeholder на реальный `local-<uuid>`.
- **Настройки**: `SyncSettings::apply_to` поверх локальных (desktop-only поля не трогаются),
  затем `sanitize()`.
- **Обложки**: отсутствующие локально хэши попадают в `covers_to_write`; записываются в
  `covers/<hash>.jpg` атомарно только после бэкапа.
- **Preview** (`MergePreview`): число новых/обновлённых/неизменных плейлистов, конфликты,
  число треков, несопоставленных и remote-local, добавленные лайки/история, изменения
  настроек, новые обложки, признак `already_up_to_date`, предупреждения.
- Слияние идемпотентно: повторный merge того же пакета в уже применённую библиотеку даёт
  `already_up_to_date = true` и не создаёт дубликатов.

## 7. Применение на Android (`features/sync.rs`)

Порядок `apply_pending`:

1. Проверка `SyncState::is_applied(packet_id)` и что хранилища не read-only.
2. Повторный расчёт merge (защита от изменений между preview и apply).
3. `write_sync_backup` → `sync-backups/sync-<ms>.json` — обычный бэкап OpenWave
   (`backup::to_backup`), пригодный для штатного восстановления.
4. `write_package_covers` — атомарная запись недостающих обложек.
5. `settings.update`, `update_library`, `flush_all`.
6. `SyncState::mark_applied` + `save` (`sync-state.json`, хранит последние 50 packet_id).
7. `settings::boot::apply_stored()` и `player::effects::update(with_saved)` — применяет тему,
   акцент, CSS, язык и FX без перезапуска.
8. `session.ack(packet_id, true)` — подтверждение Desktop (сбой ACK не откатывает применение:
   повторный пакет всё равно будет отклонён по `sync-state.json`).

Бэкап не считается синхронизацией: Desktop-бэкап по-прежнему заменяет коллекцию целиком,
а sync выполняет предсказуемое слияние с preview.

## 8. Состояние и восстановление после обрывов

- `sync-state.json`: `device_id` (генерируется один раз и переживает перезапуск),
  `last_sync_ms`, `last_packet_id`, `last_revision`, `applied_packets` (до 50).
- Обрыв на `pair`: Android повторяет подключение тем же `device_id`; Desktop при повторном
  `pair` отвечает без повторного подтверждения, если сессия ещё жива.
- Обрыв на `package`: клиент делает до 3 попыток с нарастающей паузой; сервер отдаёт тот же
  снимок (`пакет неизменен`), поэтому повтор безопасен.
- Обрыв после apply до ACK: пакет уже помечен применённым; повторный GET вернёт его снова,
  клиент отклонит его как `already_applied` до любых изменений.
- Истечение сессии/окна сопряжения: сервер закрывается, Android показывает `expired` и
  предлагает новый QR.
- Закрытие диалога Desktop отменяет сессию (`HostController::drop` → `CancellationToken`).

## 9. Ошибки UI (`SyncError::key`)

`sync.error.bad_qr`, `bad_key`, `crypto`, `network`, `server`, `timeout`,
`unsupported_protocol`, `unsupported_schema`, `already_applied`, `damaged`, `checksum`,
`cancelled`, `no_network`, `expired`, `not_paired`, `rejected`, `store`.
Все ключи присутствуют во всех 15 файлах `assets/locales/*.json` (en/ru/tr переведены,
остальные локали содержат английский текст до перевода).

## 10. Покрытие тестами (`cargo test sync::`)

- `crypto::tests`: round-trip AEAD, обнаружение подмены, SAS 6 цифр и привязка к
  сессии/устройству.
- `protocol::tests`: разбор/отклонение QR, round-trip пакета, checksum mismatch,
  неподдерживаемые schema/protocol.
- `state::tests`: сохранение `device_id`, запрет повторного packet_id, формат бэкапа.
- `merge::tests`: первый перенос (плейлисты/порядок/origins/настройки/remote-local/
  unmatched), идемпотентность без дублей, сохранение Android-only данных, конфликт по
  одному id, повреждённый пакет и несовместимая схема, relink после импорта локального
  файла, детерминированность `library_revision`.
- `host::tests`: полный цикл pair (SAS) → confirm → package с имитацией обрыва и
  ретраем → запрет повторного packet_id → ACK; отказ при несовместимой schema.
- `client::tests`: классификация retryable-ошибок (сеть/таймаут/5xx; неверный QR и
  ошибки протокола не ретраятся).
- `media::tests`: чанковая загрузка файла с проверкой байтов и расширения, отказ при
  неверном токене, `404` для отсутствующего id.

## 11. Медиа-сервер Desktop и загрузка локальных треков

Физические аудиофайлы по-прежнему **не входят** в пакет синхронизации (2.7 ГБ на
реальной коллекции), но после синхронизации Android может скачать нужный
PC-локальный трек по требованию:

- Desktop при запуске поднимает постоянный сервер на порту `41239`
  (`sync::media::start_global`, `axum`). В `sync-state.json` Desktop хранит
  `media_token` (32 случайных байта, base64url); при первом запуске токен
  генерируется и сохраняется.
- При построении пакета `host::start_host` добавляет `media_server { host, port,
  token }` (host — LAN-адрес Desktop, как в QR). Android сохраняет эти данные в
  свой `sync-state.json` при применении пакета.
- API сервера (тела — `Envelope`, `sid = "openwave-media"`, AES-256-GCM/HKDF от
  `media_token`, только частные адреса/loopback):
  - `POST /media/v1/ping` (`purpose=media-ping`) → `{ "ok": true }`;
    используется для выбора доступного адреса.
  - `POST /media/v1/manifest` (`purpose=media-manifest`, запрос `{}` без списка id):
    `{ "files": { "<id>": { "size", "ext", "available", "mtime_ms" } } }` — полный
    манифест локальных файлов Desktop под тем же AES-GCM-конвертом и `peer_allowed`
    (private/loopback), без plaintext-исключений. Запрос не содержит id, поэтому лимит
    тела media-роутов 64 КиБ не зависит от размера библиотеки; фильтрация по нужным
    телефону placeholder'ам выполняется на клиенте. Отсутствующие/неподдерживаемые файлы
    возвращаются с `available: false` (`size: 0`). Обязательный sha256 не передаётся:
    `size + mtime_ms` достаточны для оценки оффера и обнаружения изменений, а целостность
    чанков обеспечивает AES-GCM.
  - `POST /media/v1/chunk` (`purpose=media-chunk`):
    `MediaChunkRequest { id, offset, len }` → `MediaChunkResponse { data (base64),
    size, eof, ext }`. Сервер читает `local-files.json`, проверяет расширение по
    белому списку (`mp3, m4a, aac, flac, wav, ogg, opus`), канонизирует путь,
    отдаёт не более `MEDIA_CHUNK_MAX = 1 МиБ` за запрос. Файл читается только из
    существующего регулярного файла.
- Android (`features::pc_downloads`) ведёт одну последовательную персистентную очередь
  `pc-downloads.json` (`schema_version: 1`, аддитивные serde-дефолты, атомарная запись;
  файл входит в `OWN_FILES` и удаляется wipe). Состояния: `queued`, `downloading`,
  `paused`, `waiting_for_pc`, `error`, `done`; после перезапуска прерванные
  `downloading`/`waiting_for_pc` возвращаются в `queued`. Если placeholder исчез из
  библиотеки, задача получает явную ошибку `sync.download.source_gone` (в job хранится
  снапшот `title` для списка ошибок). При нажатии на «Только на ПК» / «Скачать с ПК» и при
  массовой загрузке файл чанками пишется в `data_dir/imports/<old_id>.<ext>`. Завершённые
  задачи накапливаются батчами (до `BATCH_MAX = 32`): один `api::add_local_files`, один
  `Library::relink_downloaded_batch` (один проход по плейлистам, лайкам, истории,
  `local_files`, `remote_local`, lyric_offsets) и один flush `library.json` на батч —
  вместо 933 полных перезаписей библиотеки. Трек из интерактивного тапа сразу
  воспроизводится и остаётся на устройстве после перезапуска.
- Докачка (этап 3): offset берётся из фактического размера `imports/<old_id>.part`
  после перезапуска/паузы/ожидания ПК; очередь сохраняется на смену состояния и
  каждые `PERSIST_EVERY_BYTES = 8 МиБ` (не каждый 1-МиБ чанк), а `.part` — источник
  истины по offset. `MediaClient::download_resumable` сверяет `size`/`ext` из первого
  ответа `/chunk` с сохранёнными: при изменении файла на ПК (другой размер/расширение
  или `offset > size`) один раз перезапускает загрузку с offset 0 (`on_restart`,
  ключ `sync.download.changed_restart`) и удаляет старый `.part`. Пустой `eof=true`
  принимается завершением только при `offset == size` — клиентский гарант против
  старого сервера, отдающего `eof=true` при `offset >= size`, поэтому недокачанный
  prefix никогда не финализируется как успех. При паузе/`WaitingForPc`/kill `.part`
  сохраняется для докачки; при терминальной ошибке (`missing_on_pc`, `no_space` и т.п.),
  отмене задачи или wipe `.part` удаляется и `bytes` сбрасывается.
- Проверка места: перед каждой задачей (не только перед батчем) вызывается дешёвый
  `platformCall("freeSpace")` (Android `StatFs.availableBytes`), сравнивается с
  `total_size` задачи + резерв `SPACE_MARGIN_BYTES = 8 МиБ`; при нехватке задача
  получает `sync.download.no_space` до записи чанков. Для отладки докачки на Android
  `platformCall("logPcDownload")` пишет в logcat `pc_download event=start|meta|
  checkpoint|restart offset=… total=… id=…`.
- UI (этап 4): после успешного apply sync автоматически открывается оффер
  `PcOfferDialog` (`features::pc_downloads_ui`), повторно — из «Настройки → Хранилище →
  Аудио с ПК» (`PcAudioCard`) и из раздела «С ПК» в «Библиотека → Загрузки»
  (`PcDownloadsPanel`). Оффер запрашивает полный `/media/v1/manifest`, показывает
  «На ПК: N локальных треков · объём», «Свободно на устройстве», число отсутствующих на
  ПК, выбор «Все недостающие / Избранное / плейлист» и переключатель «Только по Wi-Fi»
  (`QueueDoc.wifi_only`). Кнопка «Скачать выбранное» блокируется, если выбранный объём +
  резерв 8 МиБ не помещается в свободное место; план очереди создаётся через
  `enqueue_plan` с размерами/расширениями из манифеста, поэтому preflight каждой задачи
  знает точный размер. В «С ПК» видны прогресс (байты/проценты), статусы (включая
  «Ожидание ПК» и текст ошибки), пауза/продолжить/отмена всей очереди, повтор ошибок и
  удаление отдельной задачи.
- Фоновая загрузка (этап 5): отдельный `OpenWaveDownloadService` (`dataSync` FGS,
  `exported=false`, отдельный файл `mobile/android/OpenWaveDownloadService.kt`, не
  смешивается с playback-сервисом). Rust остаётся владельцем очереди и при каждом
  изменении/прогрессе шлёт снимок через `platformCall("downloadService")`; Kotlin держит
  foreground-уведомление с прогрессом (канал `openwave_downloads`), WifiLock
  (`WIFI_MODE_FULL_LOW_LATENCY`/`WIFI_MODE_FULL_HIGH_PERF`) и PARTIAL_WAKE_LOCK только на
  время активной передачи (`running`/`queued`) и освобождает их в `waiting`/`paused`/
  `stop`/`onDestroy`. В манифест добавлено только право
  `FOREGROUND_SERVICE_DATA_SYNC` (C6); `ACCESS_NETWORK_STATE` и `WAKE_LOCK` уже были,
  `ACCESS_WIFI_STATE` не добавлялся.
- Сетевые события: `OpenWaveNetworkMonitor` (`ConnectivityManager.NetworkCallback`) шлёт
  `nativeOnNetworkState(json)` в Rust; watcher (250 мс) применяет правила:
  airplane/offline или `wifi_only` без Wi-Fi/ethernet → активные и ожидающие задачи
  переводятся в `Paused` с ключом `sync.download.no_network`/`sync.download.wifi_wait`,
  активная загрузка отменяется с сохранением `.part`, показывается тост (для offline);
  при возврате сети автопаузы возвращаются в `Queued`, а задачи `WaitingForPc`
  проверяются `ping` к Desktop media server каждые ~5 с и автоматически продолжаются,
  когда ПК снова доступен.
- C7: если Android запретил фоновый старт `dataSync`-сервиса, Kotlin вызывает
  `nativeOnDownloadServiceBlocked()`, Rust возвращает активную задачу в `Queued` (с
  сохранением `.part`) и останавливает worker; `MainActivity.onResume` шлёт
  `nativeOnAppForeground()`, watcher снимает блокировку, повторяет запуск сервиса и
  возобновляет очередь. На Android 15+ `dataSync` FGS имеет 6-часовой лимит (для LAN
  обычно минуты); на Samsung при агрессивной оптимизации батареи может понадобиться
  разрешить OpenWave фоновую работу — в UI есть заметка.
- Клиент кэширует рабочий базовый URL и умеет fallback на `127.0.0.1` (удобно
  для `adb reverse` при закрытом Windows Firewall; в обычной LAN используется
  первый адрес). Если Desktop закрыт или недоступен, показывается
  `sync.download.no_server`.
- На Desktop сервер работает, пока открыт OpenWave; для загрузки телефон и ПК
  должны быть в одной Wi-Fi сети (при первом запуске Windows может запросить
  разрешение брандмауэра для частной сети).
