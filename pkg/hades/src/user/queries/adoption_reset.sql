DELETE FROM ticket_stage_launches;
DELETE FROM ticket_interactive_sessions;
DELETE FROM ticket_reopen_sources;
DELETE FROM ticket_stage_sequence_state;
DELETE FROM ticket_stage_settle;
DELETE FROM ticket_decision_delivery;
DELETE FROM ticket_interrupted_runs;
DELETE FROM ticket_shape_history;
DELETE FROM ticket_values;
DELETE FROM ticket_landing_dispositions;
DELETE FROM todo_dependencies;
DELETE FROM todo_todos;
DELETE FROM todo_stage_plans;
DELETE FROM ticket_stages;
DELETE FROM sonya_scope_sessions WHERE scope_kind = 'ticket';
DELETE FROM ticket_reconciliation_briefs;
DELETE FROM ticket_document_versions;
DELETE FROM ticket_documents;
DELETE FROM ticket_bundle_slots;
DELETE FROM ticket_bundle_pins;
DROP TRIGGER ticket_file_review_no_update;
DROP TRIGGER ticket_file_review_no_delete;
DROP TRIGGER ticket_file_review_submitted_notes_no_update;
DROP TRIGGER ticket_file_review_submitted_notes_no_delete;
DROP TRIGGER ticket_file_review_submitted_acceptances_no_update;
DROP TRIGGER ticket_file_review_submitted_acceptances_no_delete;
DROP TRIGGER ticket_file_review_submitted_reasons_no_update;
DROP TRIGGER ticket_file_review_submitted_reasons_no_delete;
DELETE FROM ticket_file_review_submitted_reasons;
DELETE FROM ticket_file_review_submitted_acceptances;
DELETE FROM ticket_file_review_submitted_notes;
DELETE FROM ticket_file_reviews;
DELETE FROM ticket_file_review_draft_notes;
DELETE FROM ticket_file_review_draft_acceptances;
CREATE TRIGGER ticket_file_review_no_update BEFORE UPDATE ON ticket_file_reviews
BEGIN
    SELECT RAISE(ABORT, 'submitted file review is immutable');
END;
CREATE TRIGGER ticket_file_review_no_delete BEFORE DELETE ON ticket_file_reviews
BEGIN
    SELECT RAISE(ABORT, 'submitted file review is permanent');
END;
CREATE TRIGGER ticket_file_review_submitted_notes_no_update BEFORE UPDATE ON ticket_file_review_submitted_notes
BEGIN
    SELECT RAISE(ABORT, 'submitted file review note is immutable');
END;
CREATE TRIGGER ticket_file_review_submitted_notes_no_delete BEFORE DELETE ON ticket_file_review_submitted_notes
BEGIN
    SELECT RAISE(ABORT, 'submitted file review note is permanent');
END;
CREATE TRIGGER ticket_file_review_submitted_acceptances_no_update BEFORE UPDATE ON ticket_file_review_submitted_acceptances
BEGIN
    SELECT RAISE(ABORT, 'submitted file review acceptance is immutable');
END;
CREATE TRIGGER ticket_file_review_submitted_acceptances_no_delete BEFORE DELETE ON ticket_file_review_submitted_acceptances
BEGIN
    SELECT RAISE(ABORT, 'submitted file review acceptance is permanent');
END;
CREATE TRIGGER ticket_file_review_submitted_reasons_no_update BEFORE UPDATE ON ticket_file_review_submitted_reasons
BEGIN
    SELECT RAISE(ABORT, 'submitted file review reason is immutable');
END;
CREATE TRIGGER ticket_file_review_submitted_reasons_no_delete BEFORE DELETE ON ticket_file_review_submitted_reasons
BEGIN
    SELECT RAISE(ABORT, 'submitted file review reason is permanent');
END;
DELETE FROM tickets;
DELETE FROM gate_decisions;
DELETE FROM job_record_recipients;
DELETE FROM job_record_coverage;
DELETE FROM workspace_finished_evidence;
DELETE FROM job_records;
DELETE FROM delegated_sessions;
DROP TRIGGER project_delegation_no_delete;
DELETE FROM project_delegations;
CREATE TRIGGER project_delegation_no_delete
BEFORE DELETE ON project_delegations
BEGIN
    SELECT RAISE(ABORT, 'immutable delegation');
END;
