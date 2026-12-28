-- A watched folder may start the links of a dropped container once their check found them online
-- (#66). Off for every folder that exists.
ALTER TABLE hotfolders ADD COLUMN start_containers INTEGER NOT NULL DEFAULT 0;
