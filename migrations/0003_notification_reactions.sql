CREATE TABLE IF NOT EXISTS notification_reactions (
  notification_id INTEGER NOT NULL REFERENCES notifications(id) ON DELETE CASCADE,
  github_id TEXT NOT NULL,
  reaction TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (notification_id, github_id, reaction)
);
CREATE INDEX IF NOT EXISTS notification_reactions_by_post ON notification_reactions (notification_id, reaction);
