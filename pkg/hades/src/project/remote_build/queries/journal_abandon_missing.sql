INSERT OR IGNORE INTO remote_build_journal (
    run_id, role, state, build_work_item_id, build_name, steps, answers,
    requester_kind, source_machine, workspace_identity, target_machine, authority_machine,
    staged_length, final_stdout_length, final_stderr_length, identity_frozen,
    created_at, updated_at, progress_at
) VALUES (?1, 'executor', 'abandoned', ?2, '', '[]', '{}', 'user', ?3, '', ?4, ?3,
          0, 0, 0, 1, ?5, ?5, ?5);
