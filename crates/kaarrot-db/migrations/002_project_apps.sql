-- Quick Apps: document root subfolder + template id
ALTER TABLE projects ADD COLUMN public_dir TEXT;
ALTER TABLE projects ADD COLUMN app_type TEXT NOT NULL DEFAULT 'blank';
