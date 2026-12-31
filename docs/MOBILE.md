# Мобильный форк OpenWave — заметки о переносе

> **Примечание для публичного репозитория.** Это исторические технические заметки раннего
> мобильного переноса (включая iOS-цели). Текущая публичная бета поддерживает только Android
> 0.2.8-beta.6; актуальные архитектура, сборка и проверки — в
> [ANDROID_PORT.md](ANDROID_PORT.md), [BETA.md](BETA.md) и английском [README.md](../README.md).

Этот каталог — форк [OpenWave 0.2.7](https://github.com/bebeyat/openwave), подготовленный к запуску
на **Android** и **iOS**. Десктопная сборка при этом остаётся рабочей: правки вынесены в
платформенный слой, а не размазаны по UI.

## Что изменено

| Файл | Изменение |
|---|---|
| `Cargo.toml` | Зависимости разделены по целям: для `android`/`ios` подключается мобильный рендерер Dioxus, а `rfd`, `arboard`, `open`, `souvlaki`, `discord-rich-presence`, `winresource` подключаются только на десктопе |
| `build.rs` | Выставляет `cfg(ow_mobile)` для `target_os = "android" \| "ios"` — один флаг вместо повторения кортежа целей |
| `src/platform/` | **Новый** слой ОС-абстракции: `paths` (каталог данных), `open` (ссылки/папки), `file_dialog` (пикеры), `clipboard` |
| `src/main.rs` | Две точки входа: десктоп (окно WebView2) и мобильная (`dioxus::launch`); всё оконное — под `cfg(not(ow_mobile))` |
| `src/app.rs` | На мобильных стили и JS-мосты рендерятся в дерево (`<style>`/`document::eval`), т.к. у мобильного запуска нет `with_custom_head`; CSP остаётся десктопной гарантией |
| `src/features/shell/mobile.rs` | **Новый** мобильный каркас: верхняя строка поиска, одна колонка контента, нижняя навигация, пристыкованный плеер |
| `src/features/shell/layout.rs` | `Shell` выбирает мобильный каркас под `cfg(ow_mobile)`; маршруты (`routes.rs`) не тронуты |
| `src/features/shell/window.rs` | Публичный API стал безоконным (`toggle_mini()`, `request_close()`), мобильные реализации — заглушки; трея и мини-плеера на телефоне нет |
| `src/features/shell/titlebar.rs` | `DragRegion`/`WindowControls` на мобильных рендерят пустоту |
| `src/player/media_keys.rs` | Десктоп — `souvlaki`, мобильные — заглушки под будущий `MediaSession`/`MPRemoteCommandCenter` |
| `src/features/update/` | Разделено на `desktop_impl` (самообновление) и `mobile_impl` (пусто: обновления через сторы) |
| `src/backend/proxy.rs` | CORS медиапрокси на мобильных принимает локальное семейство origin'ов (`http://localhost`, `dioxus://`, `http://127.0.0.1`), а не одну строку |
| `assets/mobile.css` | **Новый** файл: safe-area, тач-цели ≥44px, нижняя навигация. Tailwind пересобирать не нужно |

## Требования

- **Rust 1.95** (пин в `rust-toolchain.toml`)
- **Dioxus CLI** (`dx`): `cargo install dioxus-cli --locked` (версия 0.7.x под Dioxus 0.7)
- **Android**: JDK 17, Android SDK (platform 34+, build-tools), NDK 26+, `ANDROID_HOME` и
  `ANDROID_NDK_HOME`; `rustup target add aarch64-linux-android armv7-linux-androideabi`
- **iOS**: macOS + Xcode 15+, `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`
- Node.js 20+ — только если меняете стили Tailwind (`tools/npm run css`)

## Сборка

### Десктоп (проверка, что форк не сломал оригинал)

```bash
cargo build            # или cargo run
cargo test
```

### Android

```bash
rustup target add aarch64-linux-android
dx serve --platform android          # отладка на устройстве/эмуляторе
dx bundle --platform android --release   # APK/AAB
```

`dx` сам создаёт `android/` (Gradle-проект, `AndroidManifest.xml`, Kotlin-обёртку) при первом
запуске. Идентификатор приложения берётся из `Dioxus.toml` (`[bundle] identifier`).

### iOS

```bash
rustup target add aarch64-apple-ios
dx serve --platform ios
dx bundle --platform ios --release
```

## Каталог данных на мобильных

`src/platform/paths.rs` разрешает каталог в таком порядке:

1. `OPENWAVE_DATA_DIR` (тесты и отладка),
2. `ANDROID_APP_FILES_DIR` — **нативная оболочка должна выставить это значение**,
   `context.getFilesDir().getAbsolutePath()`,
3. `IOS_APP_DATA_DIR` — путь `Library/Application Support` приложения,
4. иначе — временный каталог (данные не переживут перезапуск; в `crash.log` пишется
   предупреждение).

Чтобы данные сохранялись, добавьте в сгенерированную `dx` Kotlin-активность до старта Rust:

```kotlin
// android/app/src/main/kotlin/.../MainActivity.kt
override fun onCreate(savedInstanceState: Bundle?) {
    System.setProperty("ANDROID_APP_FILES_DIR", filesDir.absolutePath)
    // или через JNI env, как ожидает ваша версия dioxus-mobile
    super.onCreate(savedInstanceState)
}
```

Для Swift (iOS) — задайте `IOS_APP_DATA_DIR` в `AppDelegate` перед вызовом Rust-точки входа.

После этого путь можно закрепить в оболочке и удалить fallback.

## Что уже работает на мобильных

- Каталог, поиск, домашняя страница, библиотека, плейлисты, настройки — весь UI на тех же
  компонентах, что и на десктопе (адаптирован шириной, а не переписан).
- Воспроизведение: тот же приём, что на десктопе — скрытый `<audio>` + loopback-прокси на
  `127.0.0.1` с одноразовым токеном. Мобильный WebView это умеет; первый запуск трека идёт по тапу,
  поэтому автоплей-политика не мешает.
- Импорт плейлистов по ссылке, тексты песен, эквалайзер/эффекты (Web Audio + AudioWorklet).
- Буфер обмена чтение/запись через `navigator.clipboard`.

## Ограничения (следующие этапы)

1. **Фоновое воспроизведение** — главное ограничение. Android приостанавливает WebView-аудио при
   уходе в фон. Нужен foreground service (`MediaBrowserServiceCompat`) + `WAKE_LOCK`; на iOS —
   Background Modes → Audio и `AVAudioSession`. Сейчас музыка играет, пока приложение на экране.
2. **Экран блокировки / медиа-кнопки** — `player/media_keys.rs` на мобильных пока заглушка; нужен
   мост на `MediaSession`/`MPRemoteCommandCenter`, который вызывает существующий
   `player::controller` (API уже готов принимать команды).
3. **Нативные пикеры файлов** — `platform/file_dialog.rs` на мобильных возвращает «отменено».
   Нужен SAF (`ACTION_OPEN_DOCUMENT`) на Android и `UIDocumentPickerViewController` на iOS.
   Импорт локальных файлов и выбор обложки/бэкапа начнут работать после этого.
4. **yt-dlp** — на Android исполнять скачанный бинарник из каталога приложения нельзя (политика
   SELinux/`noexec`). Работает прямой путь через InnerTube; fallback-движок на мобильных отключён
   (пикер бинарника — десктопный).
5. **CSP** — на мобильных не применяется (нет hook'а в head). Контент остаётся только встроенным;
   после появления нативного слоя можно ставить заголовок на ответ локального сервера.
6. **Уведомления о загрузках, Discord-статус, мини-плеер, самообновление** — десктопные функции,
   на мобильных отсутствуют осознанно.

## Как проверять без Android SDK

На машине без Rust/Android SDK можно проверить только структуру и документацию. Полная проверка:

```bash
cargo check                       # десктоп: форк обязан собираться как оригинал
cargo check --target aarch64-linux-android   # мобильный путь
```

Если ваша версия Dioxus не знает feature `mobile`, замените в `Cargo.toml` секцию для
android/ios на `features = ["desktop", "router"]`: `dioxus-desktop` умеет собираться под мобильные
цели через `wry`, и код останется тем же (гейтинг идёт по `cfg(ow_mobile)`, а не по feature).
