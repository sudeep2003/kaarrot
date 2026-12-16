ALTER TABLE projects ADD COLUMN setup_options TEXT;
ALTER TABLE projects ADD COLUMN install_status TEXT NOT NULL DEFAULT 'scaffolded';
