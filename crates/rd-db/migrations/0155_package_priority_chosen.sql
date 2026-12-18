-- Whether somebody chose a package's priority (RD-1590-06). 0 means it is inherited: the
-- category's default_priority (0154), or normal without one; it follows the package into another
-- category, a chosen one stays. Existing rows count as not chosen (owner, 2026-12-18). The
-- LinkGrabber package carries the same flag to the package it becomes.
ALTER TABLE packages ADD COLUMN priority_chosen INTEGER NOT NULL DEFAULT 0;
ALTER TABLE collector_packages ADD COLUMN priority_chosen INTEGER NOT NULL DEFAULT 0;
