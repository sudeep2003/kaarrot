-- The WordPress admin password used to be serialised into `setup_options` in
-- plain text (and from there into every project listing and project event).
-- New rows no longer carry it; this strips it from rows written before that.
-- Every other field is kept. Rows that are NULL or not JSON are left alone.
UPDATE projects
SET setup_options = json_remove(setup_options, '$.admin_password')
WHERE setup_options IS NOT NULL
  AND json_valid(setup_options)
  AND json_type(setup_options, '$.admin_password') IS NOT NULL;
