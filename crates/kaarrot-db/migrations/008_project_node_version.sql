-- The Node.js version one project is pinned to, as an installed `node_versions`
-- label (`22`, `24`). NULL — every project created before this existed, and any
-- project not pinned — means "use the global active version".
--
-- Filled from the project's `.nvmrc` / `.node-version` when it is created (if
-- that version is installed), from the project settings, or from
-- `kaarrot site update --node`. The tool runner resolves node, npm, npx, yarn,
-- pnpm and bun against it before the global choice.
ALTER TABLE projects ADD COLUMN node_version TEXT;
