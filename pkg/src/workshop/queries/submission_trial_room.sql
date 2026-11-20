SELECT i.room FROM workshop_trials t JOIN workshop_intents i ON i.id = t.intent_id WHERE t.id = ?1;
