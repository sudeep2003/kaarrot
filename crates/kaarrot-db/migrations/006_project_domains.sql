-- Additional domains and wildcards a site answers to, beside its primary
-- `<name>.test`. A child table rather than another `projects` column because
-- the value is a *set* whose members must be globally unique — see the index
-- below, which a JSON blob in a column could not express.
--
-- `domain` holds the sub-part below the local TLD, the canonical form
-- `kaarrot_core::domain::Domain` stores: `www.shop`, `acme-corp`, `*.shop`.
-- Keeping the TLD out means changing it later re-renders every name instead of
-- requiring a data migration.
--
-- `position` preserves the order the user entered, which is the order the
-- `ServerAlias` / `server_name` directives are emitted in.
CREATE TABLE IF NOT EXISTS project_domains (
    project_id  TEXT NOT NULL,
    domain      TEXT NOT NULL,
    position    INTEGER NOT NULL,
    PRIMARY KEY (project_id, domain)
);

-- One site per name. `kaarrot-projects` refuses a colliding write with a message
-- naming the other site — that is what the user sees. This index is the backstop
-- that makes the bad state unrepresentable even if a check is ever bypassed.
--
-- It covers alias-vs-alias. Alias-vs-apex and apex-vs-apex are the other two
-- cases: the second is already held by `projects.name UNIQUE`, and the first is
-- checked in code, because a site's apex is derived from its name and is
-- deliberately not duplicated into this table.
CREATE UNIQUE INDEX IF NOT EXISTS project_domains_unique_domain
    ON project_domains (domain);

CREATE INDEX IF NOT EXISTS project_domains_by_project
    ON project_domains (project_id, position);
