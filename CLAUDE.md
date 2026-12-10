# CLAUDE.md

Плагин общения для RustCloud (WASM-приложение, target `wasm32-wasip2`). Устройство описано в
[docs/design.md](docs/design.md) — читать его перед изменением доставки, правил получателя или
хранилища.

## Сборка и проверки

```sh
rustup target add wasm32-wasip2
cargo test                          # чистые модули, на хосте
cargo build --release --target wasm32-wasip2
```

Перед коммитом — то же, что гоняет CI (.github/workflows/build.yml):

```sh
cargo fmt -- --check
cargo clippy --release --locked --target wasm32-wasip2 -- -D warnings
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
node --check ui/*.js                # синтаксис страницы
```

Архив для установки: `dist/rc-talk/` = `manifest.toml` + `app.wasm` (копия
`target/wasm32-wasip2/release/rc_talk.wasm`), заархивировать в zip.

## Версии — инвариант CI

- Версия в `manifest.toml` и `Cargo.toml` обязана совпадать.
- `api` в `manifest.toml` (например `^0.2.19`) обязан совпадать с `package rustcloud:app@<версия>`
  в `wit/app.wit`. `wit/app.wit` — копия контракта из RustCloud, не править её от руки; при
  смене версии API — перенять копию.
- Push в `main` с новой версией в manifest.toml публикует release `v<version>`; для повторной
  публикации версию надо повысить.

## Как устроено

- Маршруты и `run_batch` — `src/lib.rs`; JSON API страницы — `src/api.rs` (таблица маршрутов в
  начале файла, её обновлять при добавлении маршрутов).
- Логика, где легко ошибиться, живёт в чистых модулях без вызовов хоста и покрыта тестами:
  `model.rs` (форматы), `inbox.rs` (правила получателя), `livekit.rs` (токены). Вызовы хоста —
  только в `store.rs`, `delivery.rs`, `api.rs`. Новую логику по возможности класть в чистый модуль
  с тестами на хосте (`cargo test` работает без wasm).
- Люди — это id аккаунта, не имя: контакты, участники, автор сообщения, identity в LiveKit. Имя
  показывать только в виде «Имя (логин)» (`Person::label`).
- Запись в AppData — только `write-if-match` с etag чтения; при `conflict` изменение повторяется
  поверх чужого (`store.rs`). Страница сначала отправляет, потом меняет состояние (`store::update`).
- Доставка — `jobs.add-for`, ключ задачи = id конверта (`delivery.rs`); повторная доставка должна
  оставаться безвредной.
- `ui/` вкомпилирован в wasm через `include_str!` — правки страницы требуют пересборки.
- Звонки и вложения ещё не сделаны и ждут от ядра `permissions.media` и `rustcloud.shareFile`;
  разделы «Звонки» и «Вложения» в design.md — план, не текущее поведение.

## Язык

- Код, комментарии в коде, сообщения коммитов — по-английски.
- README, docs/, UI-строки и ответы пользователю — по-русски (UI двуязычный: `{en, ru}` в
  манифесте и `ui/`).