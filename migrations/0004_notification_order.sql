ALTER TABLE notifications ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS notifications_public_order ON notifications (published, archived, pinned DESC, sort_order DESC, id DESC);
