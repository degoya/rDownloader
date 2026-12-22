-- The folders an outstanding package move carried, or may have carried, files to (RD-1580-20).
--
-- `packages.previous_destination` names where a package's data was and `destination` where it is
-- wanted. A category changed again while files were moving wrote a third folder, and the one
-- in between, which holds the files already moved, was named by no row: a stop there left them
-- behind. A move writes its target here before its first file moves, and the rows go with the
-- record of the move once everything arrived. A package without an outstanding move has none.
CREATE TABLE package_move_targets (
    package_id TEXT NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    PRIMARY KEY (package_id, path)
);
