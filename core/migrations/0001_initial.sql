CREATE TABLE repos (
    id             INTEGER PRIMARY KEY,
    local_path     TEXT UNIQUE,
    remote         TEXT UNIQUE,            -- owner/name
    default_branch TEXT,
    settings_json  TEXT NOT NULL DEFAULT '{}'
);

CREATE TABLE reviews (
    id           INTEGER PRIMARY KEY,
    repo_id      INTEGER NOT NULL REFERENCES repos (id),
    source_json  TEXT NOT NULL,
    task_title   TEXT NOT NULL,
    task_summary TEXT NOT NULL,
    task_link    TEXT,
    agent_name   TEXT,
    state        TEXT NOT NULL DEFAULT 'unread'
                 CHECK (state IN ('unread', 'in_review', 'reviewed', 'merged', 'reverted', 'closed', 'sent_back')),
    created_at   INTEGER NOT NULL,         -- unix seconds, here and below
    updated_at   INTEGER NOT NULL,
    UNIQUE (repo_id, source_json)
);

CREATE TABLE revisions (
    id              INTEGER PRIMARY KEY,
    review_id       INTEGER NOT NULL REFERENCES reviews (id) ON DELETE CASCADE,
    number          INTEGER NOT NULL,
    base_sha        TEXT NOT NULL,
    head_sha        TEXT NOT NULL,
    merged_by_agent INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    UNIQUE (review_id, number)
);

CREATE TABLE groups (
    id           INTEGER PRIMARY KEY,
    revision_id  INTEGER NOT NULL REFERENCES revisions (id) ON DELETE CASCADE,
    kind         TEXT NOT NULL CHECK (kind IN ('refactor_group', 'reading_step')),
    title        TEXT NOT NULL,
    note         TEXT,
    order_index  INTEGER NOT NULL,
    members_json TEXT NOT NULL             -- files or hunk ids
);

CREATE TABLE annotations (
    id           INTEGER PRIMARY KEY,
    revision_id  INTEGER NOT NULL REFERENCES revisions (id) ON DELETE CASCADE,
    hunk_id      TEXT NOT NULL,
    kind         TEXT NOT NULL CHECK (kind IN ('significant', 'refactor')),
    what         TEXT NOT NULL,
    why          TEXT,
    group_id     INTEGER REFERENCES groups (id) ON DELETE SET NULL,
    verification TEXT CHECK (verification IN
                 ('verified_format', 'verified_move', 'verified_rename', 'unverified', 'unsupported')),
    UNIQUE (revision_id, hunk_id)
);

CREATE TABLE hunk_views (
    revision_id INTEGER NOT NULL REFERENCES revisions (id) ON DELETE CASCADE,
    hunk_id     TEXT NOT NULL,
    viewed_at   INTEGER,
    comment     TEXT,
    PRIMARY KEY (revision_id, hunk_id)
);

CREATE TABLE feedback (
    id           INTEGER PRIMARY KEY,
    review_id    INTEGER NOT NULL REFERENCES reviews (id) ON DELETE CASCADE,
    kind         TEXT NOT NULL CHECK (kind IN ('comments', 'conflict', 'request_changes')),
    body         TEXT NOT NULL,
    context_json TEXT NOT NULL DEFAULT '{}',
    channels     TEXT NOT NULL,
    state        TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'delivered', 'handled')),
    created_at   INTEGER NOT NULL,
    delivered_at INTEGER,
    handled_at   INTEGER
);

CREATE TABLE actions (
    id          INTEGER PRIMARY KEY,
    review_id   INTEGER NOT NULL REFERENCES reviews (id) ON DELETE CASCADE,
    kind        TEXT NOT NULL,
    params_json TEXT NOT NULL DEFAULT '{}',
    backup_ref  TEXT,
    result      TEXT,
    error       TEXT,
    created_at  INTEGER NOT NULL
);
