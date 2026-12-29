-- RD-1750-05: a session that stays signed in, and the marks its browser has held.
--
-- stays is the choice made at the sign-in. The two session limits do not apply to such a row;
-- expires_at still holds what they would have made of it, so taking the choice away (stays = 0)
-- leaves an ordinary session with an ordinary end and no later setting revives it.
--
-- token_sha256 of the row is the mark in force. The browser gets a new one once a day of use
-- (renewed_at). session_marks keeps the others: handed out and not yet used (spent_at null), or
-- replaced (spent_at set). A replaced mark that turns up again later says that two hold the
-- session. Digests only, as in sessions; they go with their session.
ALTER TABLE sessions ADD COLUMN stays INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN renewed_at TEXT;

CREATE TABLE session_marks (
    token_sha256 TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    issued_at TEXT NOT NULL,
    spent_at TEXT
) WITHOUT ROWID;
CREATE INDEX session_marks_session_idx ON session_marks(session_id, spent_at);
