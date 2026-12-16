-- The background workers a Laravel project keeps running: `queue`
-- (`php artisan queue:work`), `schedule` (`php artisan schedule:work`) and
-- `horizon` (`php artisan horizon`) — the `WorkerKind` wire spelling.
--
-- A row exists only once a worker has been switched on or given arguments; no
-- row reads as "off, no extra arguments". `enabled` is the user's standing
-- intent, not the live state: an enabled worker is started with the daemon and
-- restarted when it exits, while starting or stopping one by hand leaves this
-- untouched. Live state is never stored — it is the daemon's to observe.
--
-- `extra_args` is the text appended to the artisan command, as typed (it is
-- validated before it is written). Deleting the project deletes its rows.
CREATE TABLE IF NOT EXISTS project_workers (
    project_id  TEXT NOT NULL,
    kind        TEXT NOT NULL,
    enabled     INTEGER NOT NULL DEFAULT 0,
    extra_args  TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (project_id, kind)
);
