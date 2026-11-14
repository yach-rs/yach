-- Stage placement is set only before a stage starts. NULL means the ticket's local default machine.
-- known_base_commit is the committed Git object id declared for the placement, never a checkout or timestamp.
ALTER TABLE ticket_stages ADD COLUMN placement_machine TEXT;
ALTER TABLE ticket_stages ADD COLUMN known_base_commit TEXT;
