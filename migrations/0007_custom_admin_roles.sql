CREATE TABLE IF NOT EXISTS admin_roles (
  key TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  permissions TEXT NOT NULL DEFAULT '[]',
  builtin INTEGER NOT NULL DEFAULT 0,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

INSERT OR IGNORE INTO admin_roles
  (key, name, description, permissions, builtin, sort_order, created_at, updated_at)
VALUES
  ('owner', 'Владелец', 'Полный доступ, роли, команда и безопасность',
   '["overview.read","users.manage","errors.manage","posts.manage","tickets.manage","accounts.manage","roles.manage"]',
   1, 10, CAST(strftime('%s','now') AS INTEGER), CAST(strftime('%s','now') AS INTEGER)),
  ('admin', 'Администратор', 'Пользователи, ошибки, объявления и обращения',
   '["overview.read","users.manage","errors.manage","posts.manage","tickets.manage"]',
   1, 20, CAST(strftime('%s','now') AS INTEGER), CAST(strftime('%s','now') AS INTEGER)),
  ('editor', 'Редактор', 'Объявления, медиа и порядок ленты',
   '["overview.read","posts.manage"]',
   1, 30, CAST(strftime('%s','now') AS INTEGER), CAST(strftime('%s','now') AS INTEGER)),
  ('support', 'Поддержка', 'Обращения пользователей и вложения',
   '["overview.read","tickets.manage"]',
   1, 40, CAST(strftime('%s','now') AS INTEGER), CAST(strftime('%s','now') AS INTEGER)),
  ('viewer', 'Наблюдатель', 'Просмотр обзора без изменений',
   '["overview.read"]',
   1, 50, CAST(strftime('%s','now') AS INTEGER), CAST(strftime('%s','now') AS INTEGER));

CREATE TABLE admin_accounts_new (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  username TEXT NOT NULL UNIQUE COLLATE NOCASE,
  display_name TEXT NOT NULL DEFAULT '',
  password_hash TEXT NOT NULL,
  password_salt TEXT NOT NULL,
  password_iterations INTEGER NOT NULL DEFAULT 210000,
  totp_secret TEXT,
  totp_pending TEXT,
  role TEXT NOT NULL DEFAULT 'viewer',
  active INTEGER NOT NULL DEFAULT 1,
  session_version INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  last_login_at INTEGER
);

INSERT INTO admin_accounts_new
  (id, username, display_name, password_hash, password_salt, password_iterations,
   totp_secret, totp_pending, role, active, session_version, created_at, updated_at, last_login_at)
SELECT
  id, username, display_name, password_hash, password_salt, password_iterations,
  totp_secret, totp_pending, role, active, session_version, created_at, updated_at, last_login_at
FROM admin_accounts;

DROP TABLE admin_accounts;
ALTER TABLE admin_accounts_new RENAME TO admin_accounts;
CREATE INDEX IF NOT EXISTS admin_accounts_role ON admin_accounts (role, active, username);
