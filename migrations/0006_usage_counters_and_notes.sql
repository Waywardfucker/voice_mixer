ALTER TABLE users ADD COLUMN admin_note TEXT NOT NULL DEFAULT '';

CREATE TABLE IF NOT EXISTS usage_counters (
  day TEXT NOT NULL,
  github_id TEXT NOT NULL,
  metric TEXT NOT NULL,
  value INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (day, github_id, metric)
);

CREATE INDEX IF NOT EXISTS usage_counters_by_day ON usage_counters (day DESC, metric);
