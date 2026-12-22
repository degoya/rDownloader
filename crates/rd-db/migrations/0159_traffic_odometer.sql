-- The traffic budgets' odometer keeps what removed downloads transferred (RD-1620-16).
--
-- The odometer was the sum of `downloads.committed_bytes`, so it fell with every removed row, and
-- the budgets counted nothing more until the rows left had made up for it. `past_bytes` is what
-- was transferred for rows that are gone or were put back to zero; the odometer is both together
-- and never falls for a removal.
CREATE TABLE traffic_odometer (
    id INTEGER PRIMARY KEY NOT NULL CHECK(id = 1),
    past_bytes INTEGER NOT NULL CHECK(past_bytes >= 0)
);

-- An installation that removed downloads since the last sample has a sample above today's sum. The
-- difference is what those rows had transferred: with it the odometer stands at the last sample,
-- so a running period keeps its figure, is charged nothing again and counts from the next byte.
INSERT INTO traffic_odometer (id, past_bytes)
SELECT 1, MAX(0, sampled - present)
FROM (
    SELECT
        COALESCE((
            SELECT CASE
                WHEN json_valid(value_json) AND json_type(value_json) = 'integer'
                THEN CAST(value_json AS INTEGER)
                ELSE 0
            END
            FROM settings WHERE key = 'bandwidth.total_baseline'
        ), 0) AS sampled,
        COALESCE((SELECT SUM(committed_bytes) FROM downloads), 0) AS present
);

-- A trigger rather than the deleting code: a package and a data reset take their downloads along
-- through `ON DELETE CASCADE`.
CREATE TRIGGER downloads_traffic_kept AFTER DELETE ON downloads
WHEN OLD.committed_bytes > 0
BEGIN
    UPDATE traffic_odometer SET past_bytes = past_bytes + OLD.committed_bytes WHERE id = 1;
END;
