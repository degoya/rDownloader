-- Post-processing runs of a package in a row that began and did not come to an end
-- (RD-1620-06). Written before a run begins, taken back by a run that ends and by a stop that
-- was asked for, so what is left says how often the process ended during one. Past a small number
-- the next start marks the package failed instead of beginning again.
ALTER TABLE packages ADD COLUMN postprocess_attempts INTEGER NOT NULL DEFAULT 0;
