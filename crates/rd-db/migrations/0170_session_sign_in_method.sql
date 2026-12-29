-- RD-1750-06: how a session was signed in to: password, passkey or provider.
--
-- Creating an API token or pairing a device asks for the password again. Somebody who signed in
-- with a passkey or through the identity provider may sign in afresh instead, so the session has
-- to know which it was. Empty for a session from before: that one is asked for the password.
ALTER TABLE sessions ADD COLUMN signed_in_with TEXT;
