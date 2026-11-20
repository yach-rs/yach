-- Project-owned pairing recovery, keyed by the expected authenticated machine.
CREATE TABLE project_pairing_intents (
    expected_machine_id TEXT PRIMARY KEY NOT NULL, -- Confirmed peer expected throughout retry.
    intent TEXT NOT NULL CHECK (intent IN ('same_user', 'sharing')), -- User-selected relationship.
    adoption_candidate INTEGER NOT NULL DEFAULT 0 CHECK (adoption_candidate IN (0, 1)), -- Explicit bundle recipient.
    grant_phase TEXT NOT NULL, -- Durable grant-application progress, not an authority source.
    CHECK (adoption_candidate = 0 OR intent = 'same_user')
);
