CREATE TABLE IF NOT EXISTS gateway_keys (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  label TEXT NOT NULL UNIQUE,
  key_hash TEXT NOT NULL,
  prefix TEXT NOT NULL,
  policy TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
  expires_at INTEGER,
  created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now') * 1000),
  updated_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now') * 1000)
);

CREATE UNIQUE INDEX IF NOT EXISTS gateway_keys_key_hash ON gateway_keys(key_hash);
CREATE INDEX IF NOT EXISTS gateway_keys_policy ON gateway_keys(policy);
