-- Changes is native on project and ticket pages: the ticket flows/river and project river slots are retired (canvas version 4).
UPDATE project_canvas_scripts
SET scripts_json = json_set(
    json_remove(scripts_json, '$.flows', '$.river', '$.projectRiver'),
    '$.version',
    4
)
WHERE json_extract(scripts_json, '$.version') = 3;
