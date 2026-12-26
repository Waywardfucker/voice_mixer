CREATE TABLE admin_accounts_new (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  username TEXT NOT NULL UNIQUE COLLATE NOCASE,
  display_name TEXT NOT NULL DEFAULT '',
  password_hash TEXT NOT NULL,
  password_salt TEXT NOT NULL,
  password_iterations INTEGER NOT NULL DEFAULT 100000,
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
