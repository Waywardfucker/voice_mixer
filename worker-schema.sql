CREATE TABLE IF NOT EXISTS users (
  github_id TEXT PRIMARY KEY,
  login TEXT NOT NULL,
  first_seen TEXT NOT NULL,
  last_seen TEXT NOT NULL,
  last_metric_day TEXT,
  last_event_at INTEGER NOT NULL DEFAULT 0,
  launches INTEGER NOT NULL DEFAULT 0,
  blocked INTEGER NOT NULL DEFAULT 0,
  ignore_errors INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS users_top ON users (blocked, launches DESC, last_seen DESC);

CREATE TABLE IF NOT EXISTS daily_activity (
  day TEXT NOT NULL,
  github_id TEXT NOT NULL,
  version TEXT NOT NULL,
  platform TEXT NOT NULL,
  PRIMARY KEY (day, github_id)
);

CREATE TABLE IF NOT EXISTS version_metrics (
  day TEXT NOT NULL,
  version TEXT NOT NULL,
  platform TEXT NOT NULL,
  launches INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (day, version, platform)
);

CREATE INDEX IF NOT EXISTS version_metrics_by_day ON version_metrics (day DESC, version, platform);

CREATE TABLE IF NOT EXISTS feature_usage (
  day TEXT NOT NULL,
  github_id TEXT NOT NULL,
  feature TEXT NOT NULL,
  events INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (day, github_id, feature)
);

CREATE INDEX IF NOT EXISTS feature_usage_by_day ON feature_usage (day DESC, feature);

CREATE TABLE IF NOT EXISTS error_reports (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  day TEXT NOT NULL,
  github_id TEXT NOT NULL,
  login TEXT NOT NULL,
  version TEXT NOT NULL,
  platform TEXT NOT NULL,
  code TEXT NOT NULL,
  occurrences INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL,
  state TEXT NOT NULL DEFAULT 'new',
  UNIQUE (day, github_id, code)
);

CREATE INDEX IF NOT EXISTS error_reports_inbox ON error_reports (state, created_at DESC);

CREATE TABLE IF NOT EXISTS notifications (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  title TEXT NOT NULL,
  summary TEXT NOT NULL DEFAULT '',
  body TEXT NOT NULL,
  kind TEXT NOT NULL DEFAULT 'note',
  href TEXT,
  pinned INTEGER NOT NULL DEFAULT 0,
  sort_order INTEGER NOT NULL DEFAULT 0,
  media TEXT NOT NULL DEFAULT '[]',
  published INTEGER NOT NULL DEFAULT 1,
  archived INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS notifications_public_archive ON notifications (published, archived, id DESC);
CREATE INDEX IF NOT EXISTS notifications_public_order ON notifications (published, archived, pinned DESC, sort_order DESC, id DESC);

CREATE TABLE IF NOT EXISTS notification_reactions (
  notification_id INTEGER NOT NULL REFERENCES notifications(id) ON DELETE CASCADE,
  github_id TEXT NOT NULL,
  reaction TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (notification_id, github_id, reaction)
);
CREATE INDEX IF NOT EXISTS notification_reactions_by_post ON notification_reactions (notification_id, reaction);

CREATE TABLE IF NOT EXISTS support_tickets (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  github_id TEXT NOT NULL,
  login TEXT NOT NULL,
  subject TEXT NOT NULL,
  kind TEXT NOT NULL DEFAULT 'other',
  state TEXT NOT NULL DEFAULT 'open',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS support_tickets_by_owner ON support_tickets (github_id, updated_at DESC);
CREATE INDEX IF NOT EXISTS support_tickets_by_state ON support_tickets (state, updated_at DESC);

CREATE TABLE IF NOT EXISTS support_messages (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ticket_id INTEGER NOT NULL REFERENCES support_tickets(id) ON DELETE CASCADE,
  sender_type TEXT NOT NULL CHECK (sender_type IN ('user', 'admin')),
  sender_id TEXT NOT NULL,
  sender_login TEXT NOT NULL,
  body TEXT NOT NULL,
  created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS support_messages_by_ticket ON support_messages (ticket_id, id);

CREATE TABLE IF NOT EXISTS ticket_attachments (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ticket_id INTEGER NOT NULL REFERENCES support_tickets(id) ON DELETE CASCADE,
  message_id INTEGER NOT NULL REFERENCES support_messages(id) ON DELETE CASCADE,
  original_name TEXT NOT NULL,
  media_type TEXT NOT NULL,
  size INTEGER NOT NULL,
  data BLOB NOT NULL,
  created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS ticket_attachments_by_message ON ticket_attachments (message_id, id);

CREATE TABLE IF NOT EXISTS post_media (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  original_name TEXT NOT NULL,
  media_type TEXT NOT NULL,
  size INTEGER NOT NULL,
  data BLOB NOT NULL,
  created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS post_media_created ON post_media (created_at DESC);
