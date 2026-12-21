# Развёртывание API Voice Mixer

Worker хранит аккаунты, дневные счётчики, агрегаты функций, коды ошибок и архив объявлений в Cloudflare D1. Секреты не находятся в репозитории.

## Первичная настройка

1. Установите Node.js и войдите в нужный аккаунт Cloudflare командой `npx wrangler login`.
2. Создайте базу `npx wrangler d1 create voice-mixer`.
3. Скопируйте `wrangler.toml.example` в `wrangler.toml` и замените `database_id` значением из ответа Cloudflare.
4. Примените схему командой `npx wrangler d1 execute voice-mixer --remote --file worker-schema.sql`.
5. Установите секреты Worker. Для `AUTH_SIGNING_KEY` используйте случайную строку от 32 байт. Для `ADMIN_API_TOKEN` создайте отдельный случайный секрет и установите то же значение как секрет Vercel-проекта админ-панели.

   ```sh
   npx wrangler secret put AUTH_SIGNING_KEY
   npx wrangler secret put ADMIN_API_TOKEN
   ```

6. Разверните API командой `npx wrangler deploy` и проверьте `/api/notifications`.

Ограничители частоты используют IP только как временный ключ Cloudflare Rate Limiting. Worker не записывает IP в пользовательскую базу. Ограничения по аккаунту, уникальные дневные запуски и верхние границы счётчиков дополнительно снижают последствия повторной отправки.

## Маршруты

- `POST /api/auth/session` подтверждает токен GitHub и выдаёт подписанную сессию.
- `GET /api/auth/session` проверяет сессию и статус блокировки аккаунта.
- `POST /api/metrics` принимает дневной запуск, названия функций и фиксированные коды ошибок.
- `GET /api/notifications` отдаёт страницы архива.
- `/api/admin/*` доступен только серверу закрытой панели при наличии `ADMIN_API_TOKEN`.

Панель должна обращаться к административным маршрутам через серверные обработчики Vercel. `ADMIN_API_TOKEN` нельзя отправлять в браузер или включать в публичные файлы.
