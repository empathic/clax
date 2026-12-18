//! A clax's access store's schema versions ([`super::ShellAccess`]),
//! applied in order on open; a list of its own, apart from the instance's
//! (`crate::migrations`) and an app data store's
//! (`crate::app_data`).

pub const MIGRATIONS: &[&str] = &[
    // 1: the clax's access record and what its shell object keeps beside
    // it. `record` is one row, written by the first import: the clax, the
    // instance's owner (a public ID) and whether the instance is hosted;
    // the record itself (its maker, `NULL` for the owner, whether it is
    // taken down and the revision of the newest maker notice, its link
    // access and whether its link is listed, whether its site is open to
    // the world); its generation and record version; the largest
    // generation its app object confirmed and record version the instance
    // confirmed; whether an operation other than an import has run
    // (`fenced`); and the seed of its signing key. `shares` names each
    // person (by public ID) the record shares it with. `persons` keeps each
    // person's revision, rights and display name as notices and tickets
    // told it (`rights` their JSON access array, `NULL` once removed;
    // `named` whether they have a display name). `ended_sessions` keeps each
    // session it was told ended, when it learned it (Unix seconds) and
    // whether its app object took it; `recorded_sessions` each session the
    // instance recorded a first pass of here. `instance_keys` keeps the
    // public keys the instance signs tickets with.
    "CREATE TABLE record (
        one INTEGER PRIMARY KEY CHECK (one = 1),
        clax TEXT NOT NULL,
        owner TEXT NOT NULL,
        hosted INTEGER NOT NULL,
        maker TEXT,
        taken_down INTEGER NOT NULL,
        takedown_revision INTEGER NOT NULL,
        link TEXT,
        listed INTEGER NOT NULL,
        world INTEGER NOT NULL,
        generation INTEGER NOT NULL,
        version INTEGER NOT NULL,
        app_confirmed INTEGER NOT NULL DEFAULT 0,
        instance_confirmed INTEGER NOT NULL DEFAULT 0,
        fenced INTEGER NOT NULL DEFAULT 0,
        seed BLOB NOT NULL
    );
    CREATE TABLE shares (
        person TEXT PRIMARY KEY,
        access TEXT NOT NULL
    );
    CREATE TABLE persons (
        person TEXT PRIMARY KEY,
        revision INTEGER NOT NULL,
        rights TEXT,
        named INTEGER NOT NULL
    );
    CREATE TABLE ended_sessions (
        session TEXT PRIMARY KEY,
        learned INTEGER NOT NULL,
        app_took INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE recorded_sessions (
        session TEXT PRIMARY KEY,
        person TEXT NOT NULL,
        recorded INTEGER NOT NULL
    );
    CREATE TABLE instance_keys (
        key BLOB PRIMARY KEY
    );",
    // 2: the passes it holds for a browser to fetch with a single-use code:
    // each under the SHA-256 (hex) of its code, with the site's `state` it
    // is bound to and when it expires (Unix seconds).
    "CREATE TABLE pass_codes (
        hash TEXT PRIMARY KEY,
        pass TEXT NOT NULL,
        state TEXT NOT NULL,
        expires INTEGER NOT NULL
    );",
];
