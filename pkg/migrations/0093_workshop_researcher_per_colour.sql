-- One researcher per Workshop colour: Phases (stages, tasks, publication), Context and Machines.
-- The replaced researchers' registrations and reserved conversations go; the next open registers the new ones.
DELETE FROM workshop_researchers WHERE room IN ('stages', 'tasks', 'publication', 'terrain');
DELETE FROM project_sonya_sessions
WHERE purpose IN ('researcher-stages', 'researcher-tasks', 'researcher-publication', 'researcher-terrain');
