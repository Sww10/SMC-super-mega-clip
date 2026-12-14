-- wrangler d1 execute smc --remote --file schema.sql      (again whenever it changes: it only adds)
CREATE TABLE IF NOT EXISTS themes (
  id TEXT PRIMARY KEY, code TEXT NOT NULL, colors TEXT NOT NULL, owner TEXT NOT NULL, at INTEGER NOT NULL,
  state INTEGER NOT NULL DEFAULT 0,               -- 0 waits for the developer, 1 for everybody, -1 hidden
  sum INTEGER NOT NULL DEFAULT 0, votes INTEGER NOT NULL DEFAULT 0, news TEXT NOT NULL DEFAULT '', message TEXT
);
CREATE INDEX IF NOT EXISTS themes_shown ON themes (state, at);
CREATE TABLE IF NOT EXISTS votes (
  theme TEXT NOT NULL, voter TEXT NOT NULL, who TEXT NOT NULL, score INTEGER NOT NULL CHECK (score BETWEEN 1 AND 10),
  PRIMARY KEY (theme, voter)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS letters (
  id TEXT PRIMARY KEY, kind INTEGER NOT NULL, text TEXT NOT NULL, contact TEXT NOT NULL, after TEXT NOT NULL, details TEXT NOT NULL,
  version TEXT NOT NULL, at INTEGER NOT NULL, answer TEXT NOT NULL DEFAULT '', message TEXT
);
CREATE TABLE IF NOT EXISTS hits (what TEXT NOT NULL, slot INTEGER NOT NULL, n INTEGER NOT NULL, until INTEGER NOT NULL, PRIMARY KEY (what, slot)) WITHOUT ROWID;
