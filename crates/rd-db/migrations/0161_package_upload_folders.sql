-- The folder a package has at an upload destination (RD-1650-22).
--
-- Written before the first byte is sent, so a repeated or interrupted upload goes on in the same
-- folder, also after the package was renamed, and no other package is given it meanwhile. `place`
-- names the destination without its login, `folded` is the folder's name as names are compared:
-- without regard to case, because some destinations do not tell cases apart.
CREATE TABLE package_upload_folders (
    package_id TEXT NOT NULL REFERENCES packages(id) ON DELETE CASCADE,
    place TEXT NOT NULL,
    folder TEXT NOT NULL,
    folded TEXT NOT NULL,
    PRIMARY KEY (package_id, place),
    UNIQUE (place, folded)
);
