# Voice Mixer UI и автообновление Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Устранить наложение элементов интерфейса, объединить экран поддержки с плавной анимацией и сделать статус автообновления информативным, сохранив существующие проверки безопасности.

**Architecture:** Точечно расширить существующие `src/main.rs`, `src/donate.rs` и `src/update.rs`. Layout будет выбирать вертикальную или двухколоночную схему по фактической ширине, а анимация будет храниться в `App` и рисоваться painter-ом в текущем кадре. Updater получит байтовый прогресс, но сохранит фоновый поток, SHA-256, проверку PE и атомарную замену с откатом.

**Tech Stack:** Rust 2021, eframe/egui 0.29, `ureq`, `sha2`, serde, встроенные unit-тесты Cargo.

**Spec:** `docs/superpowers/specs/2026-12-10-voice-mixer-ui-updater-design.md`

## Global Constraints

- Использовать существующие `eframe/egui`, `main.rs`, `donate.rs`, `update.rs` без новых UI-зависимостей.
- Анимация должна быть лёгкой для 60+ FPS, жить в состоянии приложения и прекращаться/становиться невидимой при переходе на другую вкладку.
- Проверка обновлений при старте остаётся фоновой и не должна задерживать окно или аудио.
- Ошибки фоновой проверки не должны показываться как аварийные; ручная проверка должна давать понятное русское сообщение.
- Не ослаблять SHA-256, проверку PE-сигнатуры, ограничения размера, откат `.old` и очистку остатков.
- Не изменять аудиодвижок, DSP, формат конфигурации или сетевой API DonateX.

## Review Focus

- Окно ровно на пороге responsive breakpoint: карточки не должны пересекаться — тест/ручная проверка `responsive_pair` в задаче 1.
- Очень длинная подпись и узкий slider row: слайдер не должен выходить за `ui.max_rect()` — unit-level geometry assertions и визуальная проверка в задаче 1.
- Повторные клики по «Поддержать» и смена вкладки во время анимации: не должно быть очереди, блокировки ввода или паники — тесты переходов `DonateAnimation` в задаче 2.
- Потоковая загрузка без `Content-Length`/с коротким или лишним телом: прогресс и валидация размера должны оставаться корректными — тесты `copy_verified`/progress в задаче 3.
- Релиз без checksum, с неверной digest или не-PE: установка должна быть отклонена до замены текущего exe — существующие и новые updater tests в задаче 3.

---

### Task 1: Сделать layout карточек и слайдеров адаптивным

**Files:**
- Modify: `src/main.rs:3124-3280` (`responsive_pair`, `slider_row`, `pct_row`, `sliders` и связанные UI-вызовы в `ui_mic`/`ui_voices`)
- Test: `src/main.rs` inline `#[cfg(test)]` helper tests, если для чистой geometry-логики потребуется вынести helper

**Interfaces:**
- Consumes: существующие callbacks `FnMut(&mut egui::Ui, bool)` и строки `slider_row`, `pct_row`, `sliders`.
- Produces: `responsive_pair` с безопасным breakpoint/min-width поведением; slider helpers, которые не требуют фиксированной ширины и ограничивают slider доступной шириной.

- [ ] **Step 1: Write the failing test**

Добавить чистый helper для выбора режима, например `fn pair_layout(width: f32) -> PairLayout`, и тесты с ширинами `760.0`, breakpoint-1, breakpoint и `1200.0`: узкие значения дают `Stacked`, достаточная ширина — `Columns`. Добавить проверки, что доступная ширина slider-а вычисляется неотрицательно при короткой строке.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test pair_layout --lib`
Expected: FAIL до появления `PairLayout`/helper или до изменения поведения.

- [ ] **Step 3: Implement adaptive helpers**

В `src/main.rs` определить минимальную безопасную ширину одной колонки и gap, выбирать две колонки только когда `ui.available_width()` позволяет разместить обе. В stacked-режиме рисовать карточки последовательно с разными `push_id`. В column-режиме ограничить каждый child фактическим rect/width. В `slider_row`, `pct_row` и `sliders` использовать `ui.available_width()`/`allocate_ui_with_layout` и `Slider::trailing_fill`, чтобы текст занимал только необходимое место, а slider получил остаток; длинные подписи переносить или размещать в доступной ширине. Не добавлять фиксированные ширины, превышающие min-width карточки.

- [ ] **Step 4: Run focused and full tests**

Run: `cargo test pair_layout --lib`
Expected: PASS.

Run: `cargo test`
Expected: PASS; существующие тесты не изменены по смыслу.

- [ ] **Step 5: Commit**

```bash
git add src/main.rs
git commit -m "fix: make egui cards responsive"
```

### Task 2: Объединить DonateX и добавить painter-анимацию

**Files:**
- Modify: `src/main.rs:205-222, 452-494, 556-670, 1980-2147, 2971-3121`
- Modify: `src/donate.rs:133-260` only where shared content needs a compact/side-by-side presentation
- Test: `src/main.rs` inline tests for animation state/math; optional `src/donate.rs` tests for formatting/layout data

**Interfaces:**
- Consumes: existing `donate::Data`, `donate::heart`, `donate::gradient_rounded`, `donate::PLATFORMS` and top-level `donate_button` response.
- Produces: an `App` animation state (start time, source/target, phase and bounded particles), painter update/render helper, and one `ui_donate` flow with no Support/Widgets tab switch.

- [ ] **Step 1: Write the failing tests**

Добавить чистые тесты для `ease_out` (0→0, 1→1, монотонность), интерполяции траектории и ограниченного числа частиц. Проверить, что повторный клик заменяет текущую анимацию, а завершённая анимация больше не просит repaint. Для DonateX зафиксировать, что единый view не зависит от `DonateView::Widgets`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test donate_animation --lib`
Expected: FAIL до появления типов/функций анимации.

- [ ] **Step 3: Implement animation state and rendering**

Добавить в `App` bounded animation state, используя `Instant`/egui input time consistently. При клике верхней кнопки передать rect кнопки или её центр в state, переключить `Tab::Donate`, не блокируя response. В `update`/Donate rendering обновлять phase, вычислять ease-out позицию к центру текущего content rect, рисовать сердце через painter, затем ограниченный пул розово-фиолетовых частиц/искорок с alpha fade. Вызывать `ctx.request_repaint()` только пока animation active; при другой вкладке не рисовать overlay и завершать/скрывать state.

- [ ] **Step 4: Replace DonateX sub-tabs with one responsive screen**

Удалить пользовательский переключатель `Support/Widgets`; оставить `DonateView` только если он нужен для совместимости, но `ui_donate` всегда показывает QR/card, кнопку DonateX, `Обновить данные`, `self.donate.start_if_needed()/poll()` и goal/top content на одном экране. Для широкой области использовать responsive pair, для узкой — вертикальный stack. Сохранить официальные ссылки, privacy text, timestamp и QR платформ. Оформить «Мы в сети» как accent card with platform icon/QR/link rows; внешние URL открыть тем же `ctx.open_url`.

- [ ] **Step 5: Run tests and inspect all views**

Run: `cargo test donate_animation --lib && cargo test`
Expected: PASS.

Ручная проверка через запущенное приложение/preview: «Микшер», «Микрофон», «Голоса», «Soundpad», «Бинды», «Настройки», «Поддержать» на узком, среднем и полном размере; ни один текст, slider или card не пересекается. Проверить клик из каждой вкладки, повторный клик и смену вкладки во время animation.

- [ ] **Step 6: Commit**

```bash
git add src/main.rs src/donate.rs
git commit -m "feat: redesign donate screen and animation"
```

### Task 3: Расширить прогресс и статусы автообновления

**Files:**
- Modify: `src/update.rs:37-50, 421-478, 525-614` (`State`, download progress callback and verified install)
- Modify: `src/main.rs:1541-1603, 2879-2939` (banner and Settings card)
- Test: `src/update.rs` inline tests for progress/edge cases

**Interfaces:**
- Consumes: existing `Release`, `copy_verified`, `download_and_replace`, `Updater::get/check/install`.
- Produces: `State::Downloading { version, downloaded, total, percent }` (or equivalent exact public fields), progress callbacks carrying bytes and total, and localized UI for current/new version, MB, percentage, changelog, manual check and errors.

- [ ] **Step 1: Write the failing tests**

Расширить тесты `copy_verified`/updater state: valid PE-sized stream reports monotonic byte progress ending at `downloaded == total`; short stream and oversized stream fail; invalid checksum and invalid `MZ` fail before successful install. Проверить, что `State::Downloading` сохраняет version/total and percent compatibility.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test copy_verified --lib`
Expected: FAIL because the state/callback does not expose byte counts yet.

- [ ] **Step 3: Implement byte-aware download progress without weakening validation**

Изменить callback и `State` так, чтобы `copy_verified` после каждого разумного шага передавал `downloaded` и `size`, а UI мог форматировать MB. Сохранить `take(size + 1)`, exact-size check, `MZ`, SHA-256, min/max limits, `sync_all`, `.new/.old`, rollback and cleanup. Если `Content-Length` отсутствует, использовать release asset size as expected total; если заголовок есть и расходится, отклонять загрузку как сейчас.

- [ ] **Step 4: Implement informative UI**

В `ui_update_banner` и Settings card показывать `CURRENT`, новую версию, `rel.notes`, bytes/MB and percentage. Для `Available` оставить кнопку установки; для `Downloading` показывать progress bar and downloaded/total; для `Ready` оставить restart. Ручная проверка должна вызывать текущий background `check` и показывать русские состояния/ошибки; startup background errors остаются тихими в состоянии/logging. Не добавлять модальный блокирующий диалог.

- [ ] **Step 5: Run updater and full verification**

Run: `cargo test update:: --lib`
Expected: PASS.

Run: `cargo test`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add src/update.rs src/main.rs
git commit -m "feat: show verified update progress"
```

### Task 4: Общая сборка и регрессионная проверка

**Files:**
- Modify only if verification exposes a concrete regression: `src/main.rs`, `src/donate.rs`, `src/update.rs`
- Test: existing Cargo test suite and built executable

**Interfaces:**
- Consumes: completed layout, DonateX, animation and updater changes.
- Produces: verified debug/release build and documented remaining limitations, if any.

- [ ] **Step 1: Format and compile**

Run: `cargo fmt -- --check`
Expected: PASS.

Run: `cargo test`
Expected: PASS.

Run: `cargo build --release`
Expected: PASS and produce the Windows executable without warnings that indicate a functional regression.

- [ ] **Step 2: Run the app and exercise responsive states**

Запустить приложение штатным способом проекта. Проверить размеры около `760 px`, `960 px` и полноэкранный режим для всех шести основных вкладок и Donate. Проверить animation at 60 FPS subjectively (no visible hitch), input remains usable, Donate data loading does not block audio/UI, and update card renders every state without overlap.

- [ ] **Step 3: Review diff and commit verification fixes**

Run: `git diff --check` and inspect `git diff --stat`.
Expected: no whitespace errors, only intended source/docs changes. If fixes were required, run focused test again and commit them with a targeted message.

- [ ] **Step 4: Final commit**

```bash
git add docs/superpowers/specs docs/superpowers/plans src/main.rs src/donate.rs src/update.rs
git commit -m "feat: polish responsive UI and updater"
```
