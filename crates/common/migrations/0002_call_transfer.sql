-- Who took the place of one of the parties (SIP address), after a transfer.
ALTER TABLE call_sessions ADD COLUMN transferred_to TEXT;
